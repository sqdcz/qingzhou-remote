import hashlib
import importlib.util
import json
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("catalog", Path(__file__).with_name("client-catalog.py"))
catalog = importlib.util.module_from_spec(spec)
spec.loader.exec_module(catalog)


class CatalogTest(unittest.TestCase):
    def test_missing_tampered_and_duplicate_files_leave_previous_version_intact(self):
        with tempfile.TemporaryDirectory() as directory:
            site = Path(directory)
            version = "1.0.1-beta.24"
            folder = site / "previews" / ("v" + version)
            folder.mkdir(parents=True)
            index = site / "client-update.json"
            index.write_bytes(b"previous")
            lines = []
            for suffix in ["Setup-1.0.1-beta.24.exe", "StreamingSuite-1.0.1-beta.24-Windows-x64.zip", "Android-1.0.1-beta.24-debug.apk"]:
                path = folder / ("QingzhouRemote-" + suffix)
                path.write_bytes(suffix.encode())
                lines.append(hashlib.sha256(path.read_bytes()).hexdigest() + "  " + path.name)
            sums = folder / "SHA256SUMS.txt"
            sums.write_text(chr(10).join(lines))
            expected = path.read_bytes()
            path.unlink()
            with self.assertRaises(FileNotFoundError):
                catalog.publish(site, version)
            path.write_bytes(b"changed")
            with self.assertRaises(ValueError):
                catalog.publish(site, version)
            self.assertEqual(index.read_bytes(), b"previous")
            path.write_bytes(expected)
            catalog.publish(site, version)
            published = index.read_bytes()
            result = json.loads(published)
            self.assertEqual(result["packages"]["android"]["size"], len(expected))
            self.assertTrue(all(p["url"].startswith("previews/v" + version + "/") for p in result["packages"].values()))
            sums.write_text(chr(10).join(lines + lines))
            with self.assertRaises(ValueError):
                catalog.publish(site, version)
            self.assertEqual(index.read_bytes(), published)


if __name__ == "__main__":
    unittest.main()
