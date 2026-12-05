#!/usr/bin/env python3
"""A scripted peer for a VIA using the `exclusive` protocol, for manual testing.

Configure the VIA to launch it over a pipe:

    [[devices]]
    type = "via/6522"
    address = 0x6000
    protocol = "exclusive"
    transport = { pipe = { command = ["python3", "util/via_exclusive_peer.py"] } }

It sends Hello on start, then logs every message the VIA sends to stderr, which the
emulator inherits. It never drives the VIA's pins. It answers each Shift Out with "not
driven", and each Shift In with the last byte the VIA shifted out to it (0x00 if none), so a
byte shifted out reads back in. Free-running Shift Outs take no reply.

    --delay-ms N   hold each reply back N ms, to exercise the VIA's wait (it gives up after
                   100 ms, logs an error, and discards the late reply)
"""

import argparse
import os
import sys
import time

HELLO = 0b1111_0001
SHIFT_OUT = 0b1110_0000
SHIFT_IN = 0b1110_0001
SHIFT_OUT_FREE = 0b1110_0010
REPLY_DRIVEN = 0b1110_1000
REPLY_NOT_DRIVEN = 0b1110_1001

# Message types that carry a data byte after the type byte.
TWO_BYTE_TYPES = {0b1000, 0b1010, 0b1011}
TWO_BYTE_SHIFTS = {0b1110_0000, 0b1110_0010, 0b1110_1000}


def log(text: str) -> None:
    print(f"via-peer: {text}", file=sys.stderr, flush=True)


def port(byte: int) -> str:
    return "B" if byte & 0b0100 else "A"


def pins(byte: int, c1: str, c2: str) -> str:
    names = [name for bit, name in ((0b10, c1), (0b01, c2)) if byte & bit]
    return "+".join(names) if names else "none"


def describe(byte: int, data: int | None) -> str:
    kind = byte >> 4
    p = port(byte)
    c1, c2 = f"C{p}1", f"C{p}2"
    if kind == 0b1000:
        return f"Port State {p} = {data:#04x}"
    if kind == 0b1001:
        return f"Ctrl State {c1}={(byte >> 1) & 1} {c2}={byte & 1}"
    if kind == 0b1010:
        return f"Reset Port {p} mask {data:#04x}, ctrl {pins(byte, c1, c2)}"
    if kind == 0b1011:
        return f"Set Port {p} mask {data:#04x}, ctrl {pins(byte, c1, c2)}"
    if kind == 0b1100:
        return f"Reset Ctrl {pins(byte, c1, c2)}"
    if kind == 0b1101:
        return f"Set Ctrl {pins(byte, c1, c2)}"
    if byte == 0b1110_0000:
        return f"Shift Out {data:#04x}"
    if byte == 0b1110_0001:
        return "Shift In"
    if byte == 0b1110_0010:
        return f"Shift Out (free-running) {data:#04x}"
    return f"unknown byte {byte:#04x}"


def needs_data(byte: int) -> bool:
    return (byte >> 4) in TWO_BYTE_TYPES or byte in TWO_BYTE_SHIFTS


def main() -> None:
    parser = argparse.ArgumentParser(description="Scripted exclusive-protocol VIA peer.")
    parser.add_argument("--delay-ms", type=float, default=0.0,
                        help="hold each shift reply back this many milliseconds")
    args = parser.parse_args()

    out = sys.stdout.buffer

    def send(data: bytes) -> None:
        out.write(data)
        out.flush()

    def reply(data: bytes, text: str) -> None:
        if args.delay_ms > 0:
            time.sleep(args.delay_ms / 1000.0)
        send(data)
        log(f"  replied {text}")

    send(bytes([HELLO]))
    log("sent Hello")

    last_shifted_out: int | None = None
    stdin = sys.stdin.fileno()
    pending: int | None = None
    while True:
        chunk = os.read(stdin, 256)
        if not chunk:
            log("the VIA closed the pipe")
            return
        for byte in chunk:
            if pending is not None:
                log(describe(pending, byte))
                if pending == SHIFT_OUT:
                    last_shifted_out = byte
                    reply(bytes([REPLY_NOT_DRIVEN]), "not driven")
                elif pending == SHIFT_OUT_FREE:
                    last_shifted_out = byte
                pending = None
            elif byte & 0x80 == 0:
                log(f"stray data byte {byte:#04x}")
            elif needs_data(byte):
                pending = byte
            else:
                log(describe(byte, None))
                if byte == SHIFT_IN:
                    data = last_shifted_out if last_shifted_out is not None else 0x00
                    reply(bytes([REPLY_DRIVEN, data]), f"driven {data:#04x}")


if __name__ == "__main__":
    try:
        main()
    except KeyboardInterrupt:
        pass
    except BrokenPipeError:
        # The emulator exited while a reply was held back. Point stdout at /dev/null so the
        # interpreter's final flush doesn't complain too.
        os.dup2(os.open(os.devnull, os.O_WRONLY), sys.stdout.fileno())
        log("the VIA closed the pipe")
