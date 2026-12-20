#!/usr/bin/env python3
"""
Headless PPSSPP integration test for cuhs-psp's EBOOT.PBP.

Creates a virtual memory stick containing a UHS 95a guide (with a `nesthint`
section embedding `=` sub-hunks plus a binary `text` hunk after 0x1A), boots
EBOOT.PBP in PPSSPPHeadless with scripted Cross/Down presses, and verifies:
  1. PPSSPP does not log any invalid memory access / crash / panic.
  2. sample.cuhs is written to ms0:/PSP/GAME/UHSReader/guides/.
  3. sample.cuhs has a valid CUHS header with all expected TOC entries
     (including Episode 2 promoted from nesthint) and decrypted text payloads.
"""

import argparse
import os
import shutil
import struct
import subprocess
import sys
from pathlib import Path

CRASH_PATTERNS = (
    "Invalid Memory Access",
    "Bad memory access",
    "Write Word at",
    "Read Word at",
    "panicked at",
    "Out of memory",
    "ERROR_KERNEL_NO_MEMORY",
    "0x80020190",
)


def derive_95a_key(main_label: bytes) -> list[int]:
    k = b"key"
    key = []
    for i, b in enumerate(main_label):
        val = b + (k[i % 3] ^ ((i + 40) & 0xFF))
        while val > 127:
            val -= 96
        key.append(max(0, val))
    return key


def encrypt_95a(data: bytes, key: list[int], variant2_text: bool) -> str:
    out = []
    for i, b in enumerate(data):
        if b < 32:
            out.append(chr(b))
            continue
        code_offset = i % len(key)
        xor_term = (code_offset + 40) if variant2_text else (i + 40)
        val = b + (key[code_offset] ^ xor_term)
        while val > 127:
            val -= 96
        out.append(chr(val))
    return "".join(out)


def build_sample_uhs() -> bytes:
    title = "Phoenix Wright Ace Attorney: Justice For All"
    key = derive_95a_key(title.encode("ascii"))
    intro_enc = encrypt_95a(b"Intro hint line", key, False)
    hint_enc = encrypt_95a(b"Present the badge", key, False)
    extra_hint_enc = encrypt_95a(b"Examine the floor near the door", key, False)
    text_line1 = encrypt_95a(b"About these hints", key, True)
    text_line2 = encrypt_95a(b"Author: Test", key, True)
    text_enc = f"{text_line1}\r\n{text_line2}"

    # Build a small realistic UHS 95a file with:
    # - Root subject (2 lines header)
    # - Ep1 subject (3 lines)
    # - Ep2 nesthint with intro + '=' embedded Day 1 subject (10 lines)
    # - Ep3 subject containing 20 extra nesthint questions to exercise the PSP allocator
    # - Binary text hunk after 0x1A (3 lines)
    extra_questions = 20
    ep3_lines = 2 + extra_questions * 4
    root_lines = 2 + 3 + 10 + ep3_lines + 3

    parts = [
        "UHS\r\n",
        "Legacy header\r\n",
        "** END OF 88A FORMAT **\r\n",
        f"{root_lines} subject\r\n",
        f"{title}\r\n",
        "3 subject\r\n",
        "Episode 1: The Lost Turnabout\r\n",
        "1 blank\r\n",
        "10 nesthint\r\n",
        "Episode 2: Reunion, and Turnabout\r\n",
        f"{intro_enc}\r\n",
        "=\r\n",
        "6 subject\r\n",
        "Day 1: June 19\r\n",
        "4 nesthint\r\n",
        "What do I do?\r\n",
        f"{hint_enc}\r\n",
        "-\r\n",
        f"{ep3_lines} subject\r\n",
        "Episode 3: Turnabout Big Top\r\n",
    ]
    for q in range(1, extra_questions + 1):
        parts.extend([
            "4 nesthint\r\n",
            f"Question {q}?\r\n",
            f"{extra_hint_enc}\r\n",
            "-\r\n",
        ])

    text_section = "".join(parts)
    placeholder = f"3 text\r\nAbout\r\n000000 0 {0:06d} {len(text_enc):04d}\r\n"
    blob_offset = len(text_section) + len(placeholder) + 1
    text_section += f"3 text\r\nAbout\r\n000000 0 {blob_offset:06d} {len(text_enc):04d}\r\n"

    raw = bytearray(text_section.encode("ascii"))
    raw.append(0x1A)
    raw.extend(text_enc.encode("ascii"))
    return bytes(raw)


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--ppsspp", required=True, help="Path to PPSSPPHeadless binary")
    parser.add_argument("--eboot", required=True, help="Path to EBOOT.PBP")
    parser.add_argument("--out-dir", required=True, help="Directory for logs, screenshots, and temp memstick")
    args = parser.parse_args()

    out_dir = Path(args.out_dir).resolve()
    memstick_dir = out_dir / "memstick"
    guides_dir = memstick_dir / "PSP" / "GAME" / "UHSReader" / "guides"
    if memstick_dir.exists():
        shutil.rmtree(memstick_dir)
    guides_dir.mkdir(parents=True, exist_ok=True)
    out_dir.mkdir(parents=True, exist_ok=True)

    sample_guide_src = Path(__file__).resolve().parent.parent / "samples" / "cuhs-user-guide.cuhs"
    if sample_guide_src.exists():
        shutil.copy2(sample_guide_src, guides_dir / "cuhs-user-guide.cuhs")
        print(f"Copied sample guide to {guides_dir / 'cuhs-user-guide.cuhs'}")

    uhs_path = guides_dir / "sample.uhs"
    cuhs_path = guides_dir / "sample.cuhs"
    uhs_bytes = build_sample_uhs()
    uhs_path.write_bytes(uhs_bytes)
    print(f"Wrote {uhs_path} ({len(uhs_bytes)} bytes)")

    # Scripted inputs (emulated seconds:sceCtrl bitmask:duration):
    # - Wait for FileChooser (shows CUHS-USER-GUIDE.CUHS and SAMPLE.UHS)
    # - 1.0s: Down  (0x0040) selects SAMPLE.UHS (Wait: 'C' < 'S' in ASCII)
    # - 1.5s: Cross (0x4000) opens ConfirmConvert for SAMPLE.UHS
    # - 2.5s: Cross (0x4000) starts conversion -> writes SAMPLE.cuhs -> opens TOC
    # - 5.0s: Down  (0x0040) highlights Episode 2 in TOC
    # - 5.5s: Cross (0x4000) opens Episode 2
    if sample_guide_src.exists():
        press_script = "1.0:0x0040:0.20,1.6:0x4000:0.25,2.6:0x4000:0.25,5.0:0x0040:0.25,5.6:0x4000:0.25"
    else:
        press_script = "1.5:0x4000:0.25,2.5:0x4000:0.25,5.0:0x0040:0.25,5.5:0x4000:0.25"
    screenshots = ",".join([
        f"0.7:{out_dir / '01_chooser.png'}",
        f"2.1:{out_dir / '02_confirm.png'}",
        f"4.5:{out_dir / '03_toc.png'}",
        f"6.5:{out_dir / '04_ep2.png'}",
    ])

    cmd = [
        str(Path(args.ppsspp).resolve()),
        "--graphics=software",
        f"--memstick={memstick_dir}",
        "--log",
        f"--press={press_script}",
        f"--screenshot-at={screenshots}",
        "--timeout-emulated=7.0",
        "--timeout-wall=90",
        str(Path(args.eboot).resolve()),
    ]
    print("Running:", " ".join(cmd))

    env = os.environ.copy()
    result = subprocess.run(
        cmd,
        env=env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        text=True,
        errors="replace",
        timeout=120,
    )

    log_path = out_dir / "ppsspp.log"
    log_path.write_text(result.stdout, encoding="utf-8")
    print(f"PPSSPPHeadless exited with code {result.returncode} (log: {len(result.stdout)} chars)")

    # Print tail of log for CI visibility
    tail = result.stdout.splitlines()[-40:]
    print("--- PPSSPP log tail ---")
    for line in tail:
        print(line)
    print("-----------------------")

    errors = []
    for pat in CRASH_PATTERNS:
        if pat.lower() in result.stdout.lower():
            errors.append(f"Crash/error signature found in PPSSPP log: {pat!r}")

    cuhs_matches = [p for p in guides_dir.iterdir() if p.is_file() and p.name.lower() == "sample.cuhs"]
    if not cuhs_matches:
        present = sorted(p.name for p in guides_dir.iterdir())
        errors.append(f"Expected output file matching sample.cuhs not found (present: {present})")
    else:
        cuhs_path = cuhs_matches[0]
        cuhs_bytes = cuhs_path.read_bytes()
        print(f"Found {cuhs_path} ({len(cuhs_bytes)} bytes)")
        if len(cuhs_bytes) < 32:
            errors.append(f"sample.cuhs is too small ({len(cuhs_bytes)} bytes)")
        else:
            magic = cuhs_bytes[0:4]
            version, flags, toc_count, node_count = struct.unpack_from("<HHII", cuhs_bytes, 4)
            print(f"CUHS header: magic={magic!r} version={version} flags={flags} toc_count={toc_count} node_count={node_count}")
            if magic != b"CUHS":
                errors.append(f"Bad CUHS magic: {magic!r}")
            if toc_count != 4:
                errors.append(f"Expected toc_count == 4 (Ep1, Ep2, Day 1, Ep3), got {toc_count}")
            for expected in (
                b"Episode 2: Reunion, and Turnabout",
                b"Intro hint line",
                b"Present the badge",
                b"Author: Test",
            ):
                if expected not in cuhs_bytes:
                    errors.append(f"Missing expected payload in sample.cuhs: {expected!r}")

    for shot in sorted(out_dir.glob("*.png")):
        print(f"Screenshot saved: {shot.name} ({shot.stat().st_size} bytes)")

    if errors:
        print("\nPSP HEADLESS TEST FAILED:", file=sys.stderr)
        for err in errors:
            print(f"  - {err}", file=sys.stderr)
        return 1

    print("\nPSP HEADLESS TEST PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
