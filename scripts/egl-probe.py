#!/usr/bin/env python3
"""Report Wayland device feedback and the actual EGL renderer, without a window."""
import argparse
import array
import ctypes as c
import json
import os
from pathlib import Path
import socket
import struct
import sys


def wayland_feedback(path):
    sock = socket.socket(socket.AF_UNIX)
    sock.settimeout(8)
    sock.connect(str(path))
    pending, descriptors = b"", []

    def send(obj, opcode, payload):
        sock.sendall(struct.pack("=II", obj, ((len(payload) + 8) << 16) | opcode) + payload)

    def event():
        nonlocal pending
        while True:
            if len(pending) >= 8:
                obj, word = struct.unpack_from("=II", pending)
                size, opcode = word >> 16, word & 65535
                if size < 8:
                    raise RuntimeError("Invalid Wayland message")
                if len(pending) >= size:
                    payload, pending = pending[8:size], pending[size:]
                    return obj, opcode, payload
            data, ancillary, flags, _ = sock.recvmsg(65536, socket.CMSG_SPACE(32 * 4))
            if not data or flags & socket.MSG_CTRUNC:
                raise RuntimeError("Incomplete Wayland response")
            pending += data
            for level, kind, raw in ancillary:
                if level == socket.SOL_SOCKET and kind == socket.SCM_RIGHTS:
                    fds = array.array("i")
                    fds.frombytes(raw[:len(raw) - len(raw) % fds.itemsize])
                    descriptors.extend(fds)

    def wire_string(value):
        raw = value.encode() + b"\0"
        return struct.pack("=I", len(raw)) + raw + b"\0" * (-len(raw) % 4)

    try:
        send(1, 1, struct.pack("=I", 2))  # get_registry
        send(1, 0, struct.pack("=I", 3))  # sync
        globals_ = []
        manager = None
        while True:
            obj, opcode, payload = event()
            if obj == 2 and opcode == 0:
                name, length = struct.unpack_from("=II", payload)
                interface = payload[8:8 + length - 1].decode()
                version = struct.unpack_from("=I", payload, 8 + (length + 3) // 4 * 4)[0]
                globals_.append({"interface": interface, "version": version})
                if interface == "zwp_linux_dmabuf_v1":
                    manager = name, version
            elif obj == 3 and opcode == 0:
                break
            elif obj == 1 and opcode == 0:
                raise RuntimeError("Wayland protocol error: " + repr(payload))
        result = {"globals": globals_, "feedback": None}
        if not manager or manager[1] < 4:
            return result
        send(2, 0, struct.pack("=I", manager[0]) + wire_string("zwp_linux_dmabuf_v1")
             + struct.pack("=II", 4, 4))
        send(4, 2, struct.pack("=I", 5))  # get_default_feedback
        feedback = {"main_device": None, "formats": [], "tranches": []}
        tranche = {}
        while True:
            obj, opcode, payload = event()
            if obj == 1 and opcode == 0:
                raise RuntimeError("Wayland protocol error: " + repr(payload))
            if obj != 5:
                continue
            if opcode == 0:  # done
                result["feedback"] = feedback
                return result
            if opcode == 1:  # format_table (fd is out of band)
                size = struct.unpack_from("=I", payload)[0]
                fd = descriptors.pop(0)
                try:
                    raw = os.pread(fd, size, 0)
                finally:
                    os.close(fd)
                if len(raw) != size or size % 16:
                    raise RuntimeError("Invalid DMA-BUF format table")
                feedback["formats"] = [{"fourcc": fmt, "modifier": modifier}
                                       for fmt, _, modifier in struct.iter_unpack("=IIQ", raw)]
            elif opcode in (2, 4):  # main_device / tranche_target_device
                length = struct.unpack_from("=I", payload)[0]
                device = int.from_bytes(payload[4:4 + length], sys.byteorder)
                if opcode == 2:
                    feedback["main_device"] = device
                else:
                    tranche["target_device"] = device
            elif opcode == 3:
                feedback["tranches"].append(tranche)
                tranche = {}
            elif opcode == 5:
                length = struct.unpack_from("=I", payload)[0]
                tranche["indices"] = list(struct.unpack("=" + "H" * (length // 2), payload[4:4 + length]))
            elif opcode == 6:
                tranche["flags"] = struct.unpack_from("=I", payload)[0]
    finally:
        for fd in descriptors:
            os.close(fd)
        sock.close()


def egl_renderer(path):
    wl = c.CDLL("libwayland-client.so.0")
    wl.wl_display_connect.argtypes, wl.wl_display_connect.restype = [c.c_char_p], c.c_void_p
    wl.wl_display_disconnect.argtypes = [c.c_void_p]
    native = wl.wl_display_connect(os.fsencode(path))
    if not native:
        raise RuntimeError("Cannot connect to the Wayland display")
    egl = c.CDLL("libEGL.so.1")
    signatures = {
        "eglGetPlatformDisplay": (c.c_void_p, [c.c_uint, c.c_void_p, c.c_void_p]),
        "eglInitialize": (c.c_uint, [c.c_void_p, c.POINTER(c.c_int), c.POINTER(c.c_int)]),
        "eglBindAPI": (c.c_uint, [c.c_uint]),
        "eglChooseConfig": (c.c_uint, [c.c_void_p, c.POINTER(c.c_int), c.POINTER(c.c_void_p), c.c_int, c.POINTER(c.c_int)]),
        "eglCreateContext": (c.c_void_p, [c.c_void_p, c.c_void_p, c.c_void_p, c.POINTER(c.c_int)]),
        "eglMakeCurrent": (c.c_uint, [c.c_void_p, c.c_void_p, c.c_void_p, c.c_void_p]),
        "eglDestroyContext": (c.c_uint, [c.c_void_p, c.c_void_p]),
        "eglTerminate": (c.c_uint, [c.c_void_p]),
        "eglGetError": (c.c_uint, []),
        "eglGetProcAddress": (c.c_void_p, [c.c_char_p]),
    }
    for name, (ret, args) in signatures.items():
        getattr(egl, name).restype, getattr(egl, name).argtypes = ret, args
    display = egl.eglGetPlatformDisplay(0x31D8, native, None)
    context = None
    try:
        major, minor = c.c_int(), c.c_int()
        if not egl.eglInitialize(display, c.byref(major), c.byref(minor)):
            raise RuntimeError("EGL initialize: " + hex(egl.eglGetError()))
        config, count = c.c_void_p(), c.c_int()
        attrs = (c.c_int * 5)(0x3040, 4, 0x3033, 0, 0x3038)
        if not egl.eglBindAPI(0x30A0) or not egl.eglChooseConfig(display, attrs, c.byref(config), 1, c.byref(count)) or not count.value:
            raise RuntimeError("EGL config: " + hex(egl.eglGetError()))
        context = egl.eglCreateContext(display, config, None, (c.c_int * 3)(0x3098, 2, 0x3038))
        if not context or not egl.eglMakeCurrent(display, None, None, context):
            raise RuntimeError("EGL context: " + hex(egl.eglGetError()))
        gl = c.CDLL("libGLESv2.so.2")
        gl.glGetString.argtypes, gl.glGetString.restype = [c.c_uint], c.c_char_p
        result = {key: gl.glGetString(enum).decode() for key, enum in
                  [("renderer", 0x1F01), ("vendor", 0x1F00), ("version", 0x1F02)]}
        query_display = egl.eglGetProcAddress(b"eglQueryDisplayAttribEXT")
        query_device = egl.eglGetProcAddress(b"eglQueryDeviceStringEXT")
        if query_display and query_device:
            query_display = c.CFUNCTYPE(c.c_uint, c.c_void_p, c.c_int, c.POINTER(c.c_ssize_t))(query_display)
            query_device = c.CFUNCTYPE(c.c_char_p, c.c_void_p, c.c_int)(query_device)
            device = c.c_ssize_t()
            if query_display(display, 0x322C, c.byref(device)):
                for key, enum in [("render_node", 0x3377), ("primary_node", 0x3233)]:
                    raw = query_device(device.value, enum)
                    if raw:
                        result[key] = os.fsdecode(raw)
        return result
    finally:
        egl.eglMakeCurrent(display, None, None, None)
        if context:
            egl.eglDestroyContext(display, context)
        egl.eglTerminate(display)
        wl.wl_display_disconnect(native)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--display", default=os.environ.get("WAYLAND_DISPLAY"))
    parser.add_argument("--runtime-dir", type=Path, default=os.environ.get("XDG_RUNTIME_DIR"))
    args = parser.parse_args()
    if not args.display or (not Path(args.display).is_absolute() and not args.runtime_dir):
        parser.error("Supply --display and --runtime-dir or their standard environment variables")
    path = Path(args.display) if Path(args.display).is_absolute() else args.runtime_dir / args.display
    result = wayland_feedback(path)
    result["egl"] = egl_renderer(path)
    print(json.dumps(result))


if __name__ == "__main__":
    main()
