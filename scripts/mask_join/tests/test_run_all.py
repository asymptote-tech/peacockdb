"""`run_all.py`: a file fails the suite by its exit code, by its own count of failed tests, or when
it prints no count."""

import pathlib
import tempfile

import run_all
import support  # noqa: F401
from harness import main

PASSING = "print('1 passed, 0 failed')\n"
QUIET_FAILURE = "print('  FAIL test_x')\nprint('0 passed, 1 failed')\n"
NO_COUNT = "print('nothing ran')\n"
EXIT_CODE = "import sys\nprint('1 passed, 0 failed')\nsys.exit(1)\n"


def test_a_file_fails_by_its_exit_code_its_failed_count_or_no_count():
    folder = pathlib.Path(tempfile.mkdtemp())
    files = []
    for name, body in (("ok", PASSING), ("quiet", QUIET_FAILURE), ("none", NO_COUNT),
                       ("code", EXIT_CODE)):
        files.append(folder / f"test_{name}.py")
        files[-1].write_text(body)
    failed, _ = run_all.failed_files(files)
    assert failed == ["test_code.py", "test_none.py", "test_quiet.py"]


if __name__ == "__main__":
    raise SystemExit(main(globals()))
