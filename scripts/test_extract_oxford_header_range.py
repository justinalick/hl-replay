"""An ignored byte range must not load the entire Oxford archive."""

import io
import unittest
from unittest.mock import Mock, patch

if __package__:
    from . import extract_oxford_fixture as ox
else:
    import extract_oxford_fixture as ox


class HeaderRange(unittest.TestCase):
    def test_ignored_range_reads_at_most_one_extra_byte(self):
        read = Mock(wraps=io.BytesIO(bytes(65536)))
        process = Mock(stdout=read)
        with patch.object(ox, "curl", return_value=process):
            with self.assertRaisesRegex(SystemExit, "range"):
                ox.read_range("trades", 512, 1023)
        read.read.assert_called_once_with(513)
        process.kill.assert_called_once()
        process.wait.assert_called_once()
        read.close.assert_called_once()

    def test_header_requires_exact_length_and_success(self):
        for size, code in [(511, 0), (512, 18), (512, 0)]:
            process = Mock(stdout=io.BytesIO(bytes(size)))
            process.wait.return_value = code
            with self.subTest(size=size, code=code), patch.object(ox, "curl", return_value=process):
                if size == 512 and not code:
                    self.assertEqual(ox.read_range("trades", 0, 511), bytes(512))
                else:
                    with self.assertRaisesRegex(SystemExit, "range"):
                        ox.read_range("trades", 0, 511)
                self.assertTrue(process.stdout.closed)
