import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'scripts'))
from key_status import report


class KeyStatus(unittest.TestCase):
    def test_redacted_slots(self):
        with tempfile.TemporaryDirectory() as root:
            p = Path(root) / ".env"
            self.assertTrue(all('未填写' in s for s in report(p)))
            p.write_text("FUYAO_API_KEY=FAKE_PRIVATE\nTDX_API_KEY=FAKE_PRIVATE\n")
            p.chmod(0o600)
            self.assertTrue(all('已填写' in s and 'PRIVATE' not in s for s in report(p)))
            with p.open('a') as out:
                out.write("TDX_API_KEY=SECOND_PRIVATE\n")
            self.assertIn("重复填写",report(p)[1])
            p.chmod(0o644)
            self.assertIn("chmod",report(p)[0])
            link = Path(root)/"alias"
            link.symlink_to(p)
            self.assertIn("文件类型",report(link)[0])
