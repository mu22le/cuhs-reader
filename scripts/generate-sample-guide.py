#!/usr/bin/env python3
"""
Generates samples/cuhs-user-guide.cuhs — a compact v1 .cuhs sample guide
explaining how to install, navigate, convert guides with, and troubleshoot
CUHS Reader.
"""

import struct
from pathlib import Path

CUHS_MAGIC = b"CUHS"
CUHS_VERSION = 1
HEADER_SIZE = 32
TOC_ENTRY_SIZE = 16
NODE_SIZE = 20
NO_INDEX = 0xFFFFFFFF

NODE_SUBJECT = 0
NODE_HINT = 1
NODE_TEXT = 2

GUIDE_TITLE = "CUHS Reader - Quick Start Guide"

SECTIONS = [
    (
        "Getting Started",
        [
            (
                NODE_HINT,
                "Where do I copy files on a PSP?",
                [
                    "Extract the release zip on your computer.",
                    "Copy the included PSP folder directly to the root of your Memory Stick (ms0:/). Merge folders if prompted.",
                    "You should end up with PSP/GAME/UHSReader/EBOOT.PBP and PSP/GAME/UHSReader/guides/cuhs-user-guide.cuhs.",
                ],
            ),
            (
                NODE_HINT,
                "Where do I copy files for PPSSPP?",
                [
                    "Open PPSSPP and locate your memstick folder (usually Documents/PPSSPP/memstick or ~/.config/ppsspp/memstick).",
                    "Copy the PSP folder into that memstick folder so EBOOT.PBP lives at memstick/PSP/GAME/UHSReader/EBOOT.PBP.",
                    "Launch CUHS Reader from the Homebrew tab or open EBOOT.PBP directly.",
                ],
            ),
            (
                NODE_HINT,
                "Where do guides go on Nintendo 3DS?",
                [
                    "Copy cuhs-3ds.3dsx (and .smdh) to sdmc:/3ds/cuhs-reader/.",
                    "Place your .cuhs or .uhs guide files inside sdmc:/3ds/cuhs-reader/guides/.",
                    "Open CUHS Reader from the Homebrew Launcher.",
                ],
            ),
        ],
    ),
    (
        "Controls & Navigation",
        [
            (
                NODE_HINT,
                "PSP Controls",
                [
                    "D-Pad Up/Down: Move cursor or scroll through revealed hints. Hold to repeat.",
                    "X (Confirm): Open file, enter section, or reveal the next hint. (Follows system O/X assignment.)",
                    "O (Back): Return to the previous screen, or refresh the file list on the main chooser.",
                    "Triangle: Jump directly back to the 2-layer Table of Contents. HOME exits the app.",
                ],
            ),
            (
                NODE_HINT,
                "Nintendo 3DS Controls",
                [
                    "D-Pad Up/Down: Move selection.",
                    "A: Open file, enter section, or reveal the next hint. B: Go back.",
                    "Select: Jump back to the Table of Contents. X: Refresh guide list. Start: Exit.",
                ],
            ),
            (
                NODE_HINT,
                "Desktop CLI (cuhs-view)",
                [
                    "Run: cuhs-view <guide.cuhs>",
                    "Up/Down (or k/j): Move cursor. Enter/Right: Open section or reveal next hint.",
                    "Esc/Left/Backspace: Go back. q: Quit.",
                ],
            ),
        ],
    ),
    (
        "Converting .uhs Guides",
        [
            (
                NODE_HINT,
                "On-Device Conversion (PSP & 3DS)",
                [
                    "Copy any .uhs guide file into your guides folder.",
                    "Select the [UHS] entry in the file chooser and confirm conversion.",
                    "CUHS Reader writes a compact .cuhs file alongside the original and opens it automatically.",
                ],
            ),
            (
                NODE_HINT,
                "Converting on Desktop with cuhs-convert",
                [
                    "Run: cuhs-convert game.uhs game.cuhs (or omit the second argument to write game.cuhs).",
                    "cuhs-convert prints format details, link resolution counts, and exact line numbers for any warnings or errors.",
                ],
            ),
            (
                NODE_HINT,
                "Supported UHS Formats",
                [
                    "Supports legacy UHS 88a as well as UHS 91a, 95a, and 96a files.",
                    "Preserves nested nesthint sections with '=' sub-sections, resolves internal link jumps in-place, and decodes binary text and credit hunks.",
                    "Embedded image/media hunks (such as hyperpng) are safely skipped with a warning.",
                ],
            ),
        ],
    ),
    (
        "Troubleshooting & About",
        [
            (
                NODE_HINT,
                "No guides appear in the file list",
                [
                    "Make sure filenames end with .cuhs or .uhs.",
                    "Place files directly inside PSP/GAME/UHSReader/guides/ (not inside extra subfolders), then press O to rescan.",
                ],
            ),
            (
                NODE_HINT,
                "Conversion failed or showed warnings",
                [
                    "If a file is empty, truncated, or has a malformed root header, conversion aborts safely with an error message instead of writing a corrupt file.",
                    "Run cuhs-convert on desktop to inspect detailed line-by-line warnings for skipped media hunks, broken links, or out-of-bounds text pointers.",
                ],
            ),
            (
                NODE_TEXT,
                "About CUHS Reader",
                [
                    "CUHS Reader - Compact Universal Hint System Reader & Converter.",
                    "Designed for fast, low-memory offline hint reading on PSP, Nintendo 3DS, and desktop terminals.",
                    "Keep this sample guide in your guides/ folder anytime you need a quick reference.",
                ],
            ),
        ],
    ),
]


def build_cuhs() -> bytes:
    pool = bytearray()

    def push_str(s: str) -> tuple[int, int]:
        off = len(pool)
        b = s.encode("utf-8")
        pool.extend(struct.pack("<H", len(b)))
        pool.extend(b)
        return off, len(b)

    def push_lines(lines: list[str]) -> int:
        off = len(pool)
        pool.extend(struct.pack("<H", len(lines)))
        for ln in lines:
            b = ln.encode("utf-8")
            pool.extend(struct.pack("<H", len(b)))
            pool.extend(b)
        return off

    nodes: list[list] = []
    # Node 0: root subject
    title_off, _ = push_str(GUIDE_TITLE)
    nodes.append([NO_INDEX, 1, len(SECTIONS), NODE_SUBJECT, 0, title_off, NO_INDEX])

    toc: list[tuple[int, int, int, int, int]] = []

    # Depth-1 section nodes occupy indices 1..len(SECTIONS)
    child_cursor = 1 + len(SECTIONS)
    for sec_idx, (sec_title, items) in enumerate(SECTIONS):
        node_idx = 1 + sec_idx
        sec_off, sec_len = push_str(sec_title)
        nodes.append([0, child_cursor, len(items), NODE_SUBJECT, 0, sec_off, NO_INDEX])
        toc.append((1, node_idx, sec_off, sec_len, len(items)))
        child_cursor += len(items)

    # Leaf nodes (hints & text)
    for sec_idx, (_, items) in enumerate(SECTIONS):
        parent_idx = 1 + sec_idx
        for ntype, label, body_lines in items:
            lbl_off, _ = push_str(label)
            pay_off = push_lines(body_lines)
            nodes.append([parent_idx, NO_INDEX, 0, ntype, 0, lbl_off, pay_off])

    toc_offset = HEADER_SIZE
    node_offset = toc_offset + len(toc) * TOC_ENTRY_SIZE
    pool_offset = node_offset + len(nodes) * NODE_SIZE

    out = bytearray()
    out.extend(
        struct.pack(
            "<4sHHIIIIII",
            CUHS_MAGIC,
            CUHS_VERSION,
            0,
            len(toc),
            len(nodes),
            toc_offset,
            node_offset,
            pool_offset,
            title_off,
        )
    )
    for depth, node_index, t_off, t_len, c_cnt in toc:
        out.extend(struct.pack("<BxxxIIHH", depth, node_index, t_off, t_len, c_cnt))
    for parent_idx, first_child, c_cnt, ntype, flags, lbl_off, pay_off in nodes:
        out.extend(
            struct.pack(
                "<IIHBBII",
                parent_idx,
                first_child,
                c_cnt,
                ntype,
                flags,
                lbl_off,
                pay_off,
            )
        )
    out.extend(pool)
    return bytes(out)


def main() -> None:
    root = Path(__file__).resolve().parent.parent
    out_path = root / "samples" / "cuhs-user-guide.cuhs"
    out_path.parent.mkdir(parents=True, exist_ok=True)
    data = build_cuhs()
    out_path.write_bytes(data)
    print(f"Wrote {out_path} ({len(data)} bytes)")


if __name__ == "__main__":
    main()
