# SPDX-License-Identifier: MIT OR Apache-2.0
"""Asks for the server from the far end of a pair of fake network cards, as another device would."""
import fcntl
import os
import struct
import sys
import time

name = sys.argv[1].encode()
for number in range(100):
    try:
        card = os.open(f"/dev/bpf{number}", os.O_RDWR)
        break
    except OSError:
        continue
fcntl.ioctl(card, 0x8020426C, struct.pack("16s16x", name))  # BIOCSETIF
fcntl.ioctl(card, 0x80044275, struct.pack("I", 1))  # BIOCSHDRCMPLT: the sender's address is ours


def total(data):
    value = sum(struct.unpack(f"!{len(data) // 2}H", data))
    while value >> 16:
        value = (value & 0xFFFF) + (value >> 16)
    return ~value & 0xFFFF


question = b"".join(bytes([len(part)]) + part for part in (b"_home-sensors", b"_tcp", b"local")) + b"\0"
dns = struct.pack("!6H", 0, 0, 1, 0, 0, 0) + question + struct.pack("!2H", 12, 1)
udp = struct.pack("!4H", 5353, 5353, 8 + len(dns), 0) + dns
source, group = bytes([10, 77, 0, 2]), bytes([224, 0, 0, 251])
head = struct.pack("!2B3H2BH", 0x45, 0, 20 + len(udp), 1, 0, 255, 17, 0) + source + group
head = head[:10] + struct.pack("!H", total(head)) + head[12:]
frame = bytes.fromhex("01005e0000fb") + bytes.fromhex("0200000a4d02") + b"\x08\x00" + head + udp
for _ in range(3):
    os.write(card, frame)
    time.sleep(1)
