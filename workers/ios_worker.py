"""Unified iOS CoreDevice mirror + audio + multitouch + keyboard worker for hoaqmaprust.

Protocol over localhost TCP (127.0.0.1:<tcp_port>, TCP_NODELAY):
  Worker -> Rust:
    [u8 kind][u32_le len][payload]
      kind = 0x01 : Annex-B HEVC access unit (start codes 00 00 00 01)
      kind = 0x02 : Raw AAC-ELD audio access unit (48 kHz stereo, 480 samples/AU)
      kind = 0x03 : UTF-8 JSON status/metadata message

  Rust -> Worker:
    [u8 cmd][u32_le len][payload]
      cmd  = 0x10 : Full touch snapshot [u8 cnt][cnt * <BBHH (cid, touching, x, y)]
      cmd  = 0x11 : Virtual HID keyboard [u8 cnt][cnt * u8 usage]
      cmd  = 0x12 : Indigo hardware button <HHB (page, code, down)
      cmd  = 0x13 : Request keyframe (RTCP PLI)
      cmd  = 0x14 : Rotate device ("left" or "right")
      cmd  = 0x1F : Graceful shutdown
"""

from __future__ import annotations

import argparse
import asyncio
from collections import deque
import contextlib
import json
import os
import socket
import struct
import sys
import traceback
import uuid
from typing import Any, Optional

# Allow passing --sp explicitly or discovering relative to python.exe
_EARLY_SP = None
for _i, _arg in enumerate(sys.argv):
    if _arg == "--sp" and _i + 1 < len(sys.argv):
        _EARLY_SP = sys.argv[_i + 1]
        break
if _EARLY_SP and os.path.isdir(_EARLY_SP) and _EARLY_SP not in sys.path:
    sys.path.insert(0, _EARLY_SP)
else:
    _fallback_sp = os.path.join(os.path.dirname(os.path.abspath(sys.executable)), "sp")
    if os.path.isdir(_fallback_sp) and _fallback_sp not in sys.path:
        sys.path.insert(0, _fallback_sp)

from pymobiledevice3 import usbmux
from pymobiledevice3.exceptions import (
    AlreadyMountedError,
    DeveloperModeIsNotEnabledError,
    NotPairedError,
    PasswordRequiredError,
    PyMobileDevice3Exception,
)
from pymobiledevice3.remote.core_device.device_info import (
    DeviceInfoService,
    display_rotation,
    select_display,
)
from pymobiledevice3.remote.core_device.display_service import DisplayService
from pymobiledevice3.remote.core_device.hid_service import (
    DIGITIZER_SURFACE_MAIN_TOUCHSCREEN,
    IndigoHIDService,
    TouchscreenContact,
    UniversalHIDServiceService,
    HID_BUTTON_STATE_DOWN,
    HID_BUTTON_STATE_UP,
    touch_session,
)
from pymobiledevice3.remote.core_device.orientation_service import OrientationService
from pymobiledevice3.remote.core_device.screen_stream import (
    ScreenStreamServer,
    _SubState,
    open_media_receiver,
)
from pymobiledevice3.remote.userspace_tunnel import UserspaceRsdTunnel
from pymobiledevice3.services.mobile_image_mounter import auto_mount

KIND_VIDEO_HEVC = 0x01
KIND_AUDIO_AAC_ELD = 0x02
KIND_STATUS_JSON = 0x03

CMD_TOUCH_SNAPSHOT = 0x10
CMD_KEYBOARD = 0x11
CMD_HW_BUTTON = 0x12
CMD_FORCE_IDR = 0x13
CMD_ROTATE = 0x14
CMD_SHUTDOWN = 0x1F

ANNEXB_SC = b"\x00\x00\x00\x01"
HID_SERVICE_NAME = UniversalHIDServiceService.SERVICE_NAME


def rotation_to_orientation_name(rot: int) -> str:
    if rot == 180:
        return "portrait-u"
    if rot in (-90, 270):
        return "landscape-a"
    if rot == 90:
        return "landscape-b"
    return "portrait"


def length_prefixed_to_annexb(
    au_payload: bytes,
    is_key: bool,
    vps: Optional[bytes] = None,
    sps: Optional[bytes] = None,
    pps: Optional[bytes] = None,
) -> bytes:
    """Convert ScreenStreamServer 4-byte-BE length-prefixed HEVC NALUs into Annex-B."""
    out = bytearray()
    if is_key and vps and sps and pps:
        for ps in (vps, sps, pps):
            out += ANNEXB_SC
            out += ps
    pos = 0
    total = len(au_payload)
    while pos + 4 <= total:
        nal_len = int.from_bytes(au_payload[pos : pos + 4], "big")
        pos += 4
        if nal_len <= 0 or pos + nal_len > total:
            break
        out += ANNEXB_SC
        out += au_payload[pos : pos + nal_len]
        pos += nal_len
    return bytes(out)


def strip_rtp_header(packet: bytes) -> Optional[bytes]:
    """Return payload after RFC 3550 RTP header, or None for RTCP / malformed packets."""
    if len(packet) < 12:
        return None
    pt = packet[1] & 0x7F
    if 64 <= pt <= 95:
        return None
    cc = packet[0] & 0x0F
    hdr_len = 12 + cc * 4
    if packet[0] & 0x10:
        if hdr_len + 4 > len(packet):
            return None
        ext_words = int.from_bytes(packet[hdr_len + 2 : hdr_len + 4], "big")
        hdr_len += 4 + ext_words * 4
    if hdr_len >= len(packet):
        return None
    return packet[hdr_len:]


class TouchSnapshotState:
    """Full-snapshot multi-touch tracker guaranteeing clean lifts on omitted/released slots."""

    def __init__(self) -> None:
        self.active: dict[int, tuple[int, int]] = {}
        self.last_sent: dict[int, tuple[int, int]] = {}

    def apply(self, entries: list[tuple[int, int, int, int]]) -> list[TouchscreenContact]:
        down: dict[int, tuple[int, int]] = {}
        explicit_up: dict[int, tuple[int, int]] = {}
        for cid, touching, x, y in entries:
            if not (0 <= cid < 5):
                continue
            cx = max(0, min(65535, int(x)))
            cy = max(0, min(65535, int(y)))
            if touching:
                down[cid] = (cx, cy)
                explicit_up.pop(cid, None)
            else:
                down.pop(cid, None)
                explicit_up[cid] = (cx, cy)

        has_edge = False
        up_contacts: list[TouchscreenContact] = []
        down_contacts: list[TouchscreenContact] = []

        # Emit lifts FIRST so atomic slot swaps (e.g., 1 -> 3) cleanly deliver
        # UITouchPhaseEnded before UITouchPhaseBegan inside the same HID report.
        for cid in sorted(list(self.active.keys())):
            if cid not in down:
                ux, uy = explicit_up.get(cid, self.active[cid])
                self.active.pop(cid, None)
                has_edge = True
                up_contacts.append(TouchscreenContact(cid, ux, uy, touching=False))

        for cid, (x, y) in sorted(down.items()):
            if cid not in self.active:
                has_edge = True
            self.active[cid] = (x, y)
            down_contacts.append(TouchscreenContact(cid, x, y, touching=True))

        contacts = up_contacts + down_contacts

        if not contacts:
            self.last_sent.clear()
            return []

        if not has_edge and down == self.last_sent:
            return []

        self.last_sent = dict(self.active)
        return contacts[:5]

    def lift_all(self) -> list[TouchscreenContact]:
        if not self.active:
            self.last_sent.clear()
            return []
        lifted = [
            TouchscreenContact(cid, xy[0], xy[1], touching=False)
            for cid, xy in sorted(self.active.items())
            if 0 <= cid < 5
        ]
        self.active.clear()
        self.last_sent.clear()
        return lifted[:5]


def parse_touch_payload(payload: bytes) -> list[tuple[int, int, int, int]]:
    if not payload:
        return []
    cnt = min(5, payload[0])
    out: list[tuple[int, int, int, int]] = []
    pos = 1
    for _ in range(cnt):
        if pos + 6 > len(payload):
            break
        cid, touching, x, y = struct.unpack_from("<BBHH", payload, pos)
        out.append((cid, touching, x, y))
        pos += 6
    return out


class HidInbox:
    """Zero-backlog 1-slot move mailbox with edge-preserving press/lift/ping-pong queue."""

    def __init__(self, max_edges: int = 24) -> None:
        self.max_edges = max_edges
        self.other: deque[tuple[int, bytes]] = deque()
        self.edges: deque[list[tuple[int, int, int, int]]] = deque()
        self.latest_move: Optional[list[tuple[int, int, int, int]]] = None
        self.last_down_mask: Optional[int] = None
        self.coalesced_count: int = 0
        self._ready: Optional[asyncio.Event] = None

    def _event(self) -> asyncio.Event:
        if self._ready is None:
            self._ready = asyncio.Event()
        return self._ready

    def put_touch_entries(self, entries: list[tuple[int, int, int, int]]) -> None:
        down_mask = 0
        for cid, touching, _, _ in entries:
            if touching and 0 <= cid < 5:
                down_mask |= 1 << cid
        if self.last_down_mask is not None and down_mask == self.last_down_mask:
            if self.latest_move is not None:
                self.coalesced_count += 1
            self.latest_move = entries
        else:
            if self.latest_move is not None:
                if len(self.edges) >= self.max_edges:
                    self.edges.popleft()
                self.edges.append(self.latest_move)
                self.latest_move = None
            if len(self.edges) >= self.max_edges:
                self.edges.popleft()
            self.edges.append(entries)
            self.last_down_mask = down_mask
        if self._ready is not None:
            self._ready.set()

    def put(self, cmd: int, payload: bytes) -> None:
        if cmd == CMD_TOUCH_SNAPSHOT:
            self.put_touch_entries(parse_touch_payload(payload))
            return
        self.other.append((cmd, payload))
        if self._ready is not None:
            self._ready.set()

    def pop_nowait(self) -> Optional[tuple[int, Any]]:
        if self.other:
            item = self.other.popleft()
            out: Optional[tuple[int, Any]] = (item[0], item[1])
        elif self.edges:
            out = (CMD_TOUCH_SNAPSHOT, self.edges.popleft())
        elif self.latest_move is not None:
            mv = self.latest_move
            self.latest_move = None
            out = (CMD_TOUCH_SNAPSHOT, mv)
        else:
            out = None
        if not self.other and not self.edges and self.latest_move is None and self._ready is not None:
            self._ready.clear()
        return out

    async def get(self, timeout: float = 0.5) -> Optional[tuple[int, Any]]:
        item = self.pop_nowait()
        if item is not None:
            return item
        ev = self._event()
        try:
            await asyncio.wait_for(ev.wait(), timeout=timeout)
        except asyncio.TimeoutError:
            return None
        return self.pop_nowait()


class TcpFrameWriter:
    def __init__(self, writer: asyncio.StreamWriter) -> None:
        self._writer = writer
        self._lock = asyncio.Lock()
        self._closed = False

    async def send_frame(self, kind: int, payload: bytes) -> None:
        if self._closed:
            return
        async with self._lock:
            if self._closed:
                return
            header = struct.pack("<BI", kind, len(payload))
            self._writer.write(header + payload)
            await self._writer.drain()

    async def send_status(self, state: str, **extra: Any) -> None:
        obj = {"state": state, **extra}
        data = json.dumps(obj, separators=(",", ":")).encode("utf-8")
        with contextlib.suppress(Exception):
            await self.send_frame(KIND_STATUS_JSON, data)

    def close(self) -> None:
        self._closed = True
        with contextlib.suppress(Exception):
            self._writer.close()


async def read_exact(reader: asyncio.StreamReader, n: int) -> bytes:
    return await reader.readexactly(n)


async def list_usb_devices() -> list[dict[str, str]]:
    devices = await usbmux.list_devices()
    out: list[dict[str, str]] = []
    for d in devices:
        out.append(
            {
                "serial": str(d.serial),
                "connection": "usb" if d.is_usb else "wifi",
            }
        )
    return out


async def run_worker(args: argparse.Namespace) -> int:
    reader, writer = await asyncio.open_connection("127.0.0.1", args.tcp_port)
    sock = writer.get_extra_info("socket")
    if sock is not None:
        with contextlib.suppress(OSError):
            sock.setsockopt(socket.IPPROTO_TCP, socket.TCP_NODELAY, 1)

    tx = TcpFrameWriter(writer)
    shutdown = asyncio.Event()
    touch_state = TouchSnapshotState()
    cmd_queue: asyncio.Queue[tuple[int, bytes]] = asyncio.Queue()
    hid_inbox = HidInbox()

    async def reader_loop() -> None:
        try:
            while not shutdown.is_set():
                hdr = await read_exact(reader, 5)
                cmd, length = struct.unpack("<BI", hdr)
                if length > 1024 * 1024:
                    break
                payload = await read_exact(reader, length) if length > 0 else b""
                if cmd == CMD_SHUTDOWN:
                    shutdown.set()
                    break
                if args.hid_only:
                    hid_inbox.put(cmd, payload)
                else:
                    cmd_queue.put_nowait((cmd, payload))
        except (asyncio.IncompleteReadError, ConnectionError, OSError, asyncio.CancelledError):
            pass
        finally:
            shutdown.set()

    reader_task = asyncio.create_task(reader_loop())

    try:
        # Pick USB device
        udid = args.udid
        if not udid:
            await tx.send_status("connecting", detail="Đang tìm iPhone qua cáp USB...")
            while not shutdown.is_set() and not udid:
                devs = await usbmux.list_devices()
                for d in devs:
                    if d.is_usb:
                        udid = d.serial
                        break
                if not udid and devs:
                    udid = devs[0].serial
                if not udid:
                    await tx.send_status("waiting", detail="Chưa phát hiện iPhone USB")
                    await asyncio.sleep(0.8)
        if shutdown.is_set() or not udid:
            return 0

        await tx.send_status("connecting", udid=udid, detail=f"Đang mở kênh CoreDevice ({udid})...")

        async with UserspaceRsdTunnel(serial=udid, autopair=True) as rsd:
            services = rsd.peer_info.get("Services", {})
            if HID_SERVICE_NAME not in services:
                await tx.send_status("connecting", udid=udid, detail="Đang nạp Developer Disk Image...")
                with contextlib.suppress(AlreadyMountedError):
                    await auto_mount(rsd)

            screen_w, screen_h, display_hz, ori_name = 828, 1792, 60, "portrait"
            display_uid: Optional[str] = None
            with contextlib.suppress(Exception):
                async with DeviceInfoService(rsd) as dinfo:
                    disp = select_display(await dinfo.get_display_info())
                    display_uid = disp.get("uniqueId")
                    w = int(disp.get("pixelWidth") or disp.get("width") or 0)
                    h = int(disp.get("pixelHeight") or disp.get("height") or 0)
                    if w <= 0 or h <= 0:
                        sz = disp.get("currentMode", {}).get("size")
                        if sz and len(sz) >= 2:
                            w, h = round(sz[0]), round(sz[1])
                    if w > 0 and h > 0:
                        screen_w, screen_h = w, h
                    hz = int(disp.get("maxRefreshRate") or disp.get("refreshRate") or 60)
                    if hz > 0:
                        display_hz = hz
                    ori_name = rotation_to_orientation_name(display_rotation(disp))

            if args.hid_only:
                await tx.send_status(
                    "connecting",
                    udid=udid,
                    screen_w=screen_w,
                    screen_h=screen_h,
                    display_hz=display_hz,
                    orientation=ori_name,
                    detail="Đang kết nối cảm ứng HID USB...",
                )
                async def _ori_watch_loop() -> None:
                    last_ori = ori_name
                    while not shutdown.is_set():
                        try:
                            async with DeviceInfoService(rsd) as dinfo:
                                async for update in dinfo.display_info_updates():
                                    if shutdown.is_set():
                                        return
                                    d = select_display(update)
                                    cur_ori = rotation_to_orientation_name(display_rotation(d))
                                    if cur_ori != last_ori:
                                        last_ori = cur_ori
                                        await tx.send_status("orientation", orientation=cur_ori)
                        except asyncio.CancelledError:
                            return
                        except Exception:
                            await asyncio.sleep(1.5)

                async with touch_session(rsd) as uhs:
                    touch_sid = DIGITIZER_SURFACE_MAIN_TOUCHSCREEN
                    try:
                        touch_sid = await uhs.touchscreen_service_id(display_uid)
                    except Exception:
                        with contextlib.suppress(Exception):
                            touch_sid = await uhs.active_touchscreen_service_id()
                    kbd_sid: Optional[int] = None
                    with contextlib.suppress(Exception):
                        kbd_sid = await uhs.create_keyboard_service()
                    indigo: Optional[IndigoHIDService] = None
                    with contextlib.suppress(Exception):
                        indigo = IndigoHIDService(rsd)
                        await indigo.connect()

                    ori_task = asyncio.create_task(_ori_watch_loop())
                    await tx.send_status(
                        "ok",
                        udid=udid,
                        screen_w=screen_w,
                        screen_h=screen_h,
                        display_hz=display_hz,
                        orientation=ori_name,
                        touch_sid=touch_sid,
                        kbd_ready=kbd_sid is not None,
                        audio_ready=False,
                        detail="Đã kết nối HID USB + QuickTime Video",
                    )

                    async def hid_only_loop() -> None:
                        nonlocal touch_sid
                        last_btn_down_t: dict[tuple[int, int], float] = {}
                        loop = asyncio.get_running_loop()
                        stats_t0 = loop.time()
                        sent_cnt = 0
                        sum_ms = 0.0
                        max_ms = 0.0
                        last_coalesced = hid_inbox.coalesced_count

                        async def _uhs_rx_pump() -> None:
                            while not shutdown.is_set():
                                try:
                                    await uhs.service._pump_one_frame()
                                except asyncio.CancelledError:
                                    return
                                except Exception as exc:
                                    if not shutdown.is_set():
                                        print(f"[ios_worker] uhs rx pump stopped: {exc}", file=sys.stderr, flush=True)
                                    return

                        rx_pump_task = asyncio.create_task(_uhs_rx_pump())
                        try:
                            while not shutdown.is_set():
                                item = await hid_inbox.get(timeout=0.5)
                                now = loop.time()
                                if now - stats_t0 >= 5.0:
                                    if sent_cnt > 0:
                                        elapsed = max(0.001, now - stats_t0)
                                        coal = hid_inbox.coalesced_count - last_coalesced
                                        h2_win = (
                                            uhs.service._outbound_budget(1)
                                            if hasattr(uhs.service, "_outbound_budget")
                                            else -1
                                        )
                                        print(
                                            f"[ios_worker] hid_stats sent={sent_cnt/elapsed:.1f}/s "
                                            f"coalesced={coal} avg_ms={sum_ms/sent_cnt:.2f} "
                                            f"max_ms={max_ms:.2f} h2_win={h2_win}",
                                            file=sys.stderr,
                                            flush=True,
                                        )
                                    stats_t0 = now
                                    sent_cnt = 0
                                    sum_ms = 0.0
                                    max_ms = 0.0
                                    last_coalesced = hid_inbox.coalesced_count
                                if item is None:
                                    continue
                                cmd, payload = item

                                if cmd == CMD_TOUCH_SNAPSHOT:
                                    entries = payload if isinstance(payload, list) else parse_touch_payload(payload)
                                    contacts = touch_state.apply(entries)
                                    if contacts:
                                        if hasattr(uhs.service, "_outbound_budget"):
                                            for _ in range(50):
                                                if uhs.service._outbound_budget(1) >= 1024:
                                                    break
                                                await asyncio.sleep(0.001)
                                        t0 = loop.time()
                                        try:
                                            await uhs.send_multitouch(contacts, service_id=touch_sid)
                                            dt_ms = (loop.time() - t0) * 1000.0
                                            sent_cnt += 1
                                            sum_ms += dt_ms
                                            if dt_ms > max_ms:
                                                max_ms = dt_ms
                                        except Exception as exc:
                                            print(f"HID-only send_multitouch error: {exc}", file=sys.stderr, flush=True)
                                            rx_pump_task.cancel()
                                            with contextlib.suppress(asyncio.CancelledError, Exception):
                                                await rx_pump_task
                                            try:
                                                new_sid = await uhs.active_touchscreen_service_id()
                                                if isinstance(new_sid, int):
                                                    touch_sid = new_sid
                                                await uhs.send_multitouch(contacts, service_id=touch_sid)
                                            except Exception as exc2:
                                                print(
                                                    f"HID-only retry failed (touch_sid={touch_sid}): {exc2}",
                                                    file=sys.stderr,
                                                    flush=True,
                                                )
                                            rx_pump_task = asyncio.create_task(_uhs_rx_pump())
                                elif cmd == CMD_KEYBOARD and kbd_sid is not None:
                                    if payload:
                                        cnt = payload[0]
                                        usages = [b for b in payload[1 : 1 + cnt] if 0 < b < 240]
                                        with contextlib.suppress(Exception):
                                            await uhs.send_keyboard(kbd_sid, usages)
                                elif cmd == CMD_HW_BUTTON and indigo is not None and len(payload) >= 5:
                                    page, code, down = struct.unpack_from("<HHB", payload, 0)
                                    btn_key = (page, code)
                                    if down:
                                        last_btn_down_t[btn_key] = loop.time()
                                    else:
                                        t_down = last_btn_down_t.pop(btn_key, None)
                                        if t_down is not None:
                                            rem = 0.045 - (loop.time() - t_down)
                                            if rem > 0:
                                                await asyncio.sleep(rem)
                                    st = HID_BUTTON_STATE_DOWN if down else HID_BUTTON_STATE_UP
                                    with contextlib.suppress(Exception):
                                        await indigo.send_button(page, code, st)
                                elif cmd == CMD_ROTATE:
                                    direction = payload.decode("utf-8", errors="ignore")
                                    if direction in ("left", "right"):
                                        with contextlib.suppress(Exception):
                                            async with OrientationService(rsd) as osvc:
                                                res = await osvc.rotate(direction)
                                            await tx.send_status("rotated", result=str(res.get("currentDeviceOrientation", "")))
                        finally:
                            rx_pump_task.cancel()
                            with contextlib.suppress(asyncio.CancelledError, Exception):
                                await rx_pump_task

                    cmd_task = asyncio.create_task(hid_only_loop())
                    await shutdown.wait()
                    for t in (cmd_task, ori_task):
                        t.cancel()
                        with contextlib.suppress(asyncio.CancelledError, Exception):
                            await t
                    lifted = touch_state.lift_all()
                    if lifted:
                        with contextlib.suppress(Exception):
                            await uhs.send_multitouch(lifted, service_id=touch_sid)
                    if kbd_sid is not None:
                        with contextlib.suppress(Exception):
                            await uhs.send_keyboard(kbd_sid, ())
                    if indigo is not None:
                        with contextlib.suppress(Exception):
                            await indigo.close()
                return 0

            # Use pymobiledevice3's proven default codec features ("FLS;SW:1;").
            # Note: forcing VRAE:0 causes iOS 27's 6 Mbps rate controller to drop
            # ~11 fps under motion (instead of adapting smoothly), which turns the
            # next P-frame into a large residual encoded as purple/green block smear.
            srv = ScreenStreamServer(
                rsd,
                ltrp_enabled=False,
                rctl_enabled=True,
                motion_idr=False,
                audio_default_on=bool(args.audio),
            )
            with contextlib.suppress(Exception):
                await srv._resolve_display()
            if srv._display_size is not None and srv._display_size[0] > 0 and srv._display_size[1] > 0:
                screen_w, screen_h = int(srv._display_size[0]), int(srv._display_size[1])
            ori_name = rotation_to_orientation_name(srv._display_rotation)

            await tx.send_status(
                "connecting",
                udid=udid,
                screen_w=screen_w,
                screen_h=screen_h,
                display_hz=display_hz,
                orientation=ori_name,
                detail="Đang khởi động luồng hình ảnh CoreDevice (FLS;SW:1;, 60fps)...",
            )

            # Start paired AAC-ELD audio stream FIRST (Xcode parity: audio then video
            # with shared client_session_id so iOS groups both as a Mirror session).
            audio_svc: Optional[DisplayService] = None
            audio_sock = None
            audio_recv_task: Optional[asyncio.Task[None]] = None
            audio_rtcp_task: Optional[asyncio.Task[None]] = None

            async def audio_loop(transport: Any) -> None:
                while not shutdown.is_set():
                    try:
                        pkt = await transport.recv(65535)
                    except (asyncio.CancelledError, OSError):
                        return
                    if len(pkt) < 12:
                        continue
                    pt = pkt[1] & 0x7F
                    if 64 <= pt <= 95:
                        continue
                    srv._audio_rtp_packets_received += 1
                    seq = int.from_bytes(pkt[2:4], "big")
                    cur_ext = srv._audio_rtp_highest_seq
                    cycles = (cur_ext >> 16) & 0xFFFF
                    last_seq16 = cur_ext & 0xFFFF
                    if seq < last_seq16 and (last_seq16 - seq) > 0x8000:
                        cycles = (cycles + 1) & 0xFFFF
                    new_ext = (cycles << 16) | seq
                    if cur_ext == 0 or ((new_ext - cur_ext) & 0xFFFFFFFF) < 0x80000000:
                        srv._audio_rtp_highest_seq = new_ext
                    au = strip_rtp_header(pkt)
                    if au:
                        with contextlib.suppress(Exception):
                            await tx.send_frame(KIND_AUDIO_AAC_ELD, au)

            if args.audio:
                try:
                    audio_svc = DisplayService(rsd)
                    await audio_svc.connect()
                    audio_sock, recv_ip = open_media_receiver(
                        audio_svc, (4 * 1024 * 1024, 1 * 1024 * 1024)
                    )
                    ans = await audio_svc.start_audio_stream(
                        receiver_ip=recv_ip,
                        receiver_port=audio_sock.port,
                        sender_ip=srv._sender_ip,
                        client_session_id=srv._shared_session_id,
                    )
                    cfg = ans.get("connection", {}).get("streamConfig", {})
                    src_port = int(cfg.get("SourcePort", 0))
                    srv._audio_local_ssrc = int(cfg.get("RemoteSSRC", 0))
                    srv._audio_remote_ssrc = int(cfg.get("LocalSSRC", 0))
                    srv._audio_rtcp_dest = (srv._sender_ip, src_port) if src_port else None
                    srv._audio_sock = audio_sock
                    audio_recv_task = asyncio.create_task(audio_loop(audio_sock))
                    if srv._audio_rtcp_dest and srv._audio_local_ssrc and srv._audio_remote_ssrc:
                        audio_rtcp_task = asyncio.create_task(srv._audio_rtcp_send_loop(audio_sock))
                except Exception as exc:
                    await tx.send_status("info", detail=f"Âm thanh iOS không khả dụng: {exc}")

            # Register subscriber BEFORE starting stream so opening IDR is never missed.
            sub_q: asyncio.Queue[bytes] = asyncio.Queue(maxsize=64)
            sub_state = _SubState()
            sub_state.mark_needs_key(asyncio.get_running_loop().time())
            srv._subscribers[sub_q] = sub_state

            await asyncio.wait_for(srv._ensure_fresh_stream(force=False), timeout=15.0)
            if srv._init_sequence is not None and sub_q.empty():
                with contextlib.suppress(asyncio.QueueFull):
                    sub_q.put_nowait(srv._init_sequence)
                    sub_state.needs_key = False
            with contextlib.suppress(Exception):
                await srv._send_rtcp_pli()

            # Start forwarding video IMMEDIATELY without waiting for HID handshakes.
            async def video_forward_loop() -> None:
                loop = asyncio.get_running_loop()
                rate_t = loop.time()
                rate_bytes = 0
                while not shutdown.is_set():
                    try:
                        msg = await asyncio.wait_for(sub_q.get(), timeout=0.5)
                    except asyncio.TimeoutError:
                        continue
                    if len(msg) < 5:
                        continue
                    ftype = msg[4]
                    body = msg[5:]
                    if ftype in (0, 1, 2):
                        is_key = ftype in (0, 2)
                        annexb = length_prefixed_to_annexb(
                            body, is_key, srv._vps_nal, srv._sps_nal, srv._pps_nal
                        )
                        if annexb:
                            rate_bytes += len(annexb)
                            await tx.send_frame(KIND_VIDEO_HEVC, annexb)
                        now = loop.time()
                        if now - rate_t >= 0.5:
                            mbps = (rate_bytes * 8.0) / ((now - rate_t) * 1_000_000.0)
                            rate_bytes = 0
                            rate_t = now
                            await tx.send_status("bitrate", mbps=round(mbps, 2))
                    elif ftype == 4:
                        with contextlib.suppress(Exception):
                            rot_obj = json.loads(body.decode("utf-8", errors="replace"))
                            r_deg = int(rot_obj.get("rotation", 0))
                            await tx.send_status(
                                "orientation",
                                orientation=rotation_to_orientation_name(r_deg),
                                rotation=r_deg,
                            )
                    elif ftype == 5:
                        with contextlib.suppress(Exception):
                            online_obj = json.loads(body.decode("utf-8", errors="replace"))
                            if online_obj.get("disconnected"):
                                await tx.send_status(
                                    "error",
                                    code="device_disconnected",
                                    detail="iPhone đã ngắt kết nối USB",
                                )
                                shutdown.set()
                                return

            video_task = asyncio.create_task(video_forward_loop())
            rctl_task = asyncio.create_task(srv._rctl_feedback_loop())
            keep_awake_task = asyncio.create_task(srv._keep_awake_loop())
            display_mon_task = asyncio.create_task(srv._display_monitor_loop())
            watchdog_task = asyncio.create_task(srv._stall_watchdog())

            # Open UniversalHID + IndigoHID on the SAME active media stream
            uhs = UniversalHIDServiceService(rsd)
            await uhs.connect()
            touch_sid = DIGITIZER_SURFACE_MAIN_TOUCHSCREEN
            try:
                touch_sid = await uhs.touchscreen_service_id(srv._display_unique_id)
            except Exception:
                with contextlib.suppress(Exception):
                    touch_sid = await uhs.active_touchscreen_service_id()
            kbd_sid: Optional[int] = None
            with contextlib.suppress(Exception):
                kbd_sid = await uhs.create_keyboard_service()

            indigo: Optional[IndigoHIDService] = None
            with contextlib.suppress(Exception):
                indigo = IndigoHIDService(rsd)
                await indigo.connect()

            await tx.send_status(
                "ok",
                udid=udid,
                screen_w=screen_w,
                screen_h=screen_h,
                display_hz=display_hz,
                orientation=ori_name,
                touch_sid=touch_sid,
                kbd_ready=kbd_sid is not None,
                audio_ready=audio_recv_task is not None,
                detail="Đã kết nối CoreDevice USB (FLS;SW:1; 60fps + HID)",
            )

            async def _reconnect_uhs() -> None:
                nonlocal uhs, touch_sid, kbd_sid
                with contextlib.suppress(Exception):
                    await uhs.close()
                uhs = UniversalHIDServiceService(rsd)
                await uhs.connect()
                try:
                    touch_sid = await uhs.touchscreen_service_id(srv._display_unique_id)
                except Exception:
                    with contextlib.suppress(Exception):
                        touch_sid = await uhs.active_touchscreen_service_id()
                with contextlib.suppress(Exception):
                    kbd_sid = await uhs.create_keyboard_service()

            async def hid_cmd_loop() -> None:
                pending: Optional[tuple[int, bytes]] = None
                last_btn_down_t: dict[tuple[int, int], float] = {}
                loop = asyncio.get_running_loop()
                while not shutdown.is_set():
                    if pending is not None:
                        cmd, payload = pending
                        pending = None
                    else:
                        try:
                            cmd, payload = await asyncio.wait_for(cmd_queue.get(), timeout=0.5)
                        except asyncio.TimeoutError:
                            continue

                    if cmd == CMD_TOUCH_SNAPSHOT:
                        entries = parse_touch_payload(payload)
                        # Edge-preserving move coalescing while keeping every press/lift edge
                        if not cmd_queue.empty():
                            cur_down = {c for c, t, _, _ in entries if t}
                            if cur_down == set(touch_state.active.keys()):
                                while not cmd_queue.empty():
                                    nc, np = cmd_queue.get_nowait()
                                    if nc == CMD_TOUCH_SNAPSHOT:
                                        ne = parse_touch_payload(np)
                                        nd = {c for c, t, _, _ in ne if t}
                                        if nd == cur_down:
                                            entries = ne
                                            continue
                                    pending = (nc, np)
                                    break
                        contacts = touch_state.apply(entries)
                        if contacts:
                            try:
                                await uhs.send_multitouch(contacts, service_id=touch_sid)
                            except Exception as exc:
                                print(f"HID send_multitouch error: {exc}; reconnecting...", file=sys.stderr, flush=True)
                                try:
                                    await _reconnect_uhs()
                                    await uhs.send_multitouch(contacts, service_id=touch_sid)
                                except Exception as exc2:
                                    print(f"HID reconnect/retry failed: {exc2}", file=sys.stderr, flush=True)
                    elif cmd == CMD_KEYBOARD and kbd_sid is not None:
                        if payload:
                            cnt = payload[0]
                            usages = [b for b in payload[1 : 1 + cnt] if 0 < b < 240]
                            try:
                                await uhs.send_keyboard(kbd_sid, usages)
                            except Exception as exc:
                                print(f"HID send_keyboard error: {exc}; reconnecting...", file=sys.stderr, flush=True)
                                with contextlib.suppress(Exception):
                                    await _reconnect_uhs()
                                    if kbd_sid is not None:
                                        await uhs.send_keyboard(kbd_sid, usages)
                    elif cmd == CMD_HW_BUTTON and indigo is not None and len(payload) >= 5:
                        page, code, down = struct.unpack_from("<HHB", payload, 0)
                        btn_key = (page, code)
                        if down:
                            last_btn_down_t[btn_key] = loop.time()
                        else:
                            t_down = last_btn_down_t.pop(btn_key, None)
                            if t_down is not None:
                                rem = 0.045 - (loop.time() - t_down)
                                if rem > 0:
                                    await asyncio.sleep(rem)
                        st = HID_BUTTON_STATE_DOWN if down else HID_BUTTON_STATE_UP
                        with contextlib.suppress(Exception):
                            await indigo.send_button(page, code, st)
                    elif cmd == CMD_FORCE_IDR:
                        with contextlib.suppress(Exception):
                            srv._request_recovery_idr(reason="rust-pli")
                    elif cmd == CMD_ROTATE:
                        direction = payload.decode("utf-8", errors="ignore")
                        if direction in ("left", "right"):
                            with contextlib.suppress(Exception):
                                async with OrientationService(rsd) as osvc:
                                    res = await osvc.rotate(direction)
                                await tx.send_status("rotated", result=str(res.get("currentDeviceOrientation", "")))

            cmd_task = asyncio.create_task(hid_cmd_loop())

            wait_shutdown = asyncio.create_task(shutdown.wait())
            wait_disconnect = asyncio.create_task(srv._device_disconnected.wait())
            try:
                await asyncio.wait(
                    {wait_shutdown, wait_disconnect},
                    return_when=asyncio.FIRST_COMPLETED,
                )
            finally:
                wait_shutdown.cancel()
                wait_disconnect.cancel()
                with contextlib.suppress(asyncio.CancelledError, Exception):
                    await wait_shutdown
                with contextlib.suppress(asyncio.CancelledError, Exception):
                    await wait_disconnect

            for t in (
                video_task,
                cmd_task,
                rctl_task,
                keep_awake_task,
                display_mon_task,
                watchdog_task,
                audio_recv_task,
                audio_rtcp_task,
            ):
                if t is not None:
                    t.cancel()
                    with contextlib.suppress(asyncio.CancelledError, Exception):
                        await t

            # Clean lift of all held contacts & keys before teardown
            lifted = touch_state.lift_all()
            if lifted:
                with contextlib.suppress(Exception):
                    await uhs.send_multitouch(lifted, service_id=touch_sid)
            if kbd_sid is not None:
                with contextlib.suppress(Exception):
                    await uhs.send_keyboard(kbd_sid, ())

            with contextlib.suppress(Exception):
                await uhs.close()
            if indigo is not None:
                with contextlib.suppress(Exception):
                    await indigo.close()
            if audio_sock is not None:
                with contextlib.suppress(Exception):
                    audio_sock.close()
            if audio_svc is not None:
                with contextlib.suppress(Exception):
                    await audio_svc.stop_media_stream(stop_all=True)
                with contextlib.suppress(Exception):
                    await audio_svc.close()
            with contextlib.suppress(Exception):
                await srv._stop_active_stream()
            with contextlib.suppress(Exception):
                srv._subscribers.pop(sub_q, None)

    except PasswordRequiredError:
        await tx.send_status("error", code="device_locked", detail="Hãy mở khóa màn hình iPhone")
        return 2
    except DeveloperModeIsNotEnabledError:
        await tx.send_status("error", code="dev_mode_off", detail="Hãy bật Chế độ nhà phát triển trên iPhone")
        return 3
    except NotPairedError:
        await tx.send_status("error", code="not_paired", detail="Hãy mở khóa iPhone và bấm Tin cậy máy tính này")
        return 4
    except (PyMobileDevice3Exception, OSError, asyncio.TimeoutError, RuntimeError) as exc:
        await tx.send_status("error", code="ios_error", detail=str(exc)[:260])
        return 5
    except Exception as exc:
        traceback.print_exc(file=sys.stderr)
        await tx.send_status(
            "error",
            code="worker_exception",
            detail=f"{type(exc).__name__}: {exc}"[:260],
        )
        return 6
    finally:
        reader_task.cancel()
        with contextlib.suppress(asyncio.CancelledError, Exception):
            await reader_task
        tx.close()
    return 0


def run_selftest() -> int:
    # 1. Verify HEVC length-prefixed -> Annex-B conversion
    vps, sps, pps, idr = b"\x40\x01\xaa", b"\x42\x01\xbb", b"\x44\x01\xcc", b"\x26\x01\xdd\xee"
    lp = len(idr).to_bytes(4, "big") + idr
    ab = length_prefixed_to_annexb(lp, True, vps, sps, pps)
    expected = ANNEXB_SC + vps + ANNEXB_SC + sps + ANNEXB_SC + pps + ANNEXB_SC + idr
    assert ab == expected, f"Annex-B mismatch: {ab!r} != {expected!r}"

    # 2. Verify RTP header stripping (fixed + CSRC + extension + RTCP ignore)
    rtp = bytes([0x90, 96, 0x00, 0x01, 0, 0, 0, 0, 0, 0, 0, 1, 0xBE, 0xDE, 0x00, 0x01, 1, 2, 3, 4, 0xDE, 0xAD])
    assert strip_rtp_header(rtp) == b"\xDE\xAD"
    rtcp = bytes([0x80, 200]) + b"\x00" * 16
    assert strip_rtp_header(rtcp) is None

    # 3. Verify full-snapshot touch lift & dedupe
    ts = TouchSnapshotState()
    c1 = ts.apply([(4, 1, 1000, 2000)])
    assert [(c.identity, c.x, c.y, c.touching) for c in c1] == [(4, 1000, 2000, True)]
    assert ts.apply([(4, 1, 1000, 2000)]) == []  # duplicate stationary frame suppressed
    c2 = ts.apply([])  # omitted contact MUST lift cleanly!
    assert [(c.identity, c.x, c.y, c.touching) for c in c2] == [(4, 1000, 2000, False)]
    assert ts.active == {}

    # 4. Verify rotation mapping
    assert rotation_to_orientation_name(0) == "portrait"
    assert rotation_to_orientation_name(180) == "portrait-u"
    assert rotation_to_orientation_name(-90) == "landscape-a"
    assert rotation_to_orientation_name(90) == "landscape-b"

    # 5. Verify _SubState compatibility with bundled pymobiledevice3
    st = _SubState()
    st.mark_needs_key(0.0)
    assert st.needs_key is True

    # 6. Verify HidInbox edge-preserving move coalescing
    ib = HidInbox()
    ib.put_touch_entries([(1, 1, 1000, 1000)])
    ib.put_touch_entries([(1, 1, 1200, 1000)])
    ib.put_touch_entries([(1, 1, 1400, 1000)])
    ib.put_touch_entries([(1, 1, 1400, 1000), (2, 1, 5000, 5000)])
    ib.put_touch_entries([(1, 1, 1600, 1000), (2, 1, 5000, 5000)])
    ib.put_touch_entries([(1, 1, 1600, 1000)])
    assert ib.coalesced_count == 1
    out = []
    while True:
        it = ib.pop_nowait()
        if it is None:
            break
        out.append(it[1])
    assert out == [
        [(1, 1, 1000, 1000)],
        [(1, 1, 1400, 1000)],
        [(1, 1, 1400, 1000), (2, 1, 5000, 5000)],
        [(1, 1, 1600, 1000), (2, 1, 5000, 5000)],
        [(1, 1, 1600, 1000)],
    ], f"HidInbox mismatch: {out!r}"

    print("SELFTEST_OK")
    return 0


def main() -> int:
    p = argparse.ArgumentParser()
    p.add_argument("--sp", type=str, default=None)
    p.add_argument("--list", action="store_true")
    p.add_argument("--selftest", action="store_true")
    p.add_argument("--tcp-port", type=int, default=0)
    p.add_argument("--udid", type=str, default=None)
    p.add_argument("--audio", type=int, default=1)
    p.add_argument("--hid-only", action="store_true")
    args = p.parse_args()

    if args.selftest:
        return run_selftest()
    if args.list:
        try:
            devs = asyncio.run(list_usb_devices())
            print(json.dumps(devs))
            return 0
        except Exception as exc:
            print(json.dumps([]), file=sys.stdout)
            print(f"usbmux error: {exc}", file=sys.stderr)
            return 1
    if args.tcp_port <= 0:
        print("--tcp-port required", file=sys.stderr)
        return 2
    return asyncio.run(run_worker(args))


if __name__ == "__main__":
    raise SystemExit(main())
