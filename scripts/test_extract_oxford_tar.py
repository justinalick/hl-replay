"""Do not select an hour using only the first hundred bytes of its header."""

import io
import tarfile
import unittest
from unittest.mock import patch

if __package__:
    from . import extract_oxford_fixture as ox
else:
    import extract_oxford_fixture as ox


class HeaderTests(unittest.TestCase):
    def setUp(self):
        self.target = "20251201/0.gz"

    def locate(self, first, damage=False):
        stream = io.BytesIO()
        with tarfile.open(fileobj=stream, mode="w", format=tarfile.USTAR_FORMAT) as archive:
            for name, content in [(first, b"earlier"), (self.target, b"current")]:
                info = tarfile.TarInfo(name)
                info.size = len(content)
                archive.addfile(info, io.BytesIO(content))
        raw = stream.getvalue()
        if damage:
            raw = raw.replace(first.encode(), self.target.encode(), 1)
        with patch.object(ox, "read_range", lambda url, a, b: raw[a:b + 1]):
            offset, size = ox.find_tar_member("archive", self.target)
        return raw[offset:offset + size]

    def test_corrupted_hour_is_detected(self):
        with self.assertRaisesRegex(SystemExit, "checksum"):
            self.locate("20251201/1.gz", damage=True)

    def test_ustar_directory_is_part_of_name(self):
        self.assertEqual(self.locate("x" * 99 + "/" + self.target), b"current")

    def test_other_hour_is_skipped(self):
        self.assertEqual(self.locate("20251201/1.gz"), b"current")

    def test_status_reader_stops_at_tar_end_marker(self):
        with self.assertRaisesRegex(SystemExit, "not found"):
            ox.read_status_tar(iter([bytes(1024)]), self.target, 1)
