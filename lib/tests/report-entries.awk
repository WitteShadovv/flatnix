# SPDX-License-Identifier: GPL-3.0-or-later
#
# report.txt with each logical line on one line, for grep in the tests: a
# line indented by 2, 6 or 8+ columns (a wrapped continuation, or a group's
# CHECK/NOTE line) joins the line above it with one space
# (lib/tests/test_mkprofile.py and tests/vm/helpers.py report_entries).
{
  match($0, /^ */)
  ind = RLENGTH
  if (n && $0 ~ /[^ ]/ && (ind == 2 || ind == 6 || ind >= 8)) {
    sub(/^ +/, "")
    buf = buf " " $0
  } else {
    if (n) print buf
    buf = $0
    n = 1
  }
}
END { if (n) print buf }
