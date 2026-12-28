"""Runs a command and writes the time that each line of its output was read, in microseconds."""

import subprocess
import sys
import time

command = sys.argv[1:]
process = subprocess.Popen(command, stdout=subprocess.PIPE, text=True, bufsize=1)
for line in process.stdout:
    print(time.time_ns() // 1000, line.rstrip("\n"), flush=True)
