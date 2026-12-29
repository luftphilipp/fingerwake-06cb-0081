"""The signed programs. They are not part of this project; see sensor_programs.py."""
import sensor_programs

init_hardcoded = lambda: sensor_programs.load('init')  # noqa: E731
reset_blob = lambda: sensor_programs.load('reset')  # noqa: E731
db_write_enable = lambda: sensor_programs.load('write_enable')  # noqa: E731
