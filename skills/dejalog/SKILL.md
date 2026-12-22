---
name: dejalog
description: Compress log files and JSON lines into very small archives with the dejalog command, verify them, restore them, or find lines inside them. Use when the user wants to archive logs, save storage or transfer on logs, or read or search a .deja file.
---

# Archive logs with dejalog

1. Check that it fits: text logs or JSON lines that will rarely be read again. It handles about 1 MB/s
   per thread both ways, so tell the user the expected time before starting on more than 1 GB.
2. Compress: `dejalog compress FILE...` writes `FILE.deja` next to each file and keeps the original.
   Add `--index` if the user will look up ids in it later, `-b 64` or more for the smallest files, `-t 1` if memory is short (up to 700 MB per thread).
3. Verify: `dejalog test FILE.deja`. Exit status 0 means every block matches its checksum.
4. Delete originals only if the user asked for it, and only after step 3.

To answer a question about an archive, use `dejalog grep "text" FILE.deja -n`. It restores in memory
every block that can match, which is all of them without an index: for more than one or two searches, run `dejalog decompress` once and
search the restored file.
