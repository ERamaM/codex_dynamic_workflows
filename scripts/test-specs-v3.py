"""Offline consistency checks for the v3 handoff. Run with Python 3."""
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
SPECS = ROOT / "specs"
ORDER = ["14.5", *map(str, range(15, 24))]


class Handoff(unittest.TestCase):
    def test_chain(self):
        index = (SPECS / "README.md").read_text(encoding="utf-8")
        previous = "M14"
        for number in ORDER:
            files = list(SPECS.glob(f"M{number}-*.md"))
            self.assertEqual(len(files), 1, number)
            path = files[0]
            self.assertIn(f"]({path.name})", index)
            body = path.read_text(encoding="utf-8")
            self.assertIn(f"Requiere {previous} ", body)
            tasks = re.findall(r"^### (T\d+) ", body, re.M)
            self.assertGreaterEqual(len(tasks), 4, path)
            self.assertEqual(tasks, [f"T{i+1}" for i in range(len(tasks))])
            for task in tasks:
                self.assertRegex(body, rf"(?m)^- \[[ xX]\] M{re.escape(number)}-{task} ")
            previous = "M" + number

    def test_contracts_and_links(self):
        design = SPECS / "02-diseno-v3.md"
        self.assertTrue(design.is_file())
        for path in [design, *[p for n in ORDER for p in SPECS.glob(f"M{n}-*.md")]]:
            body = path.read_text(encoding="utf-8")
            for link in re.findall(r"\]\(([^)#]+)", body):
                if not link.startswith("https://"):
                    self.assertTrue((path.parent / link).is_file(), (path, link))
            if path != design:
                for heading in ("Contrato", "Pruebas", "Recuperación", "Aceptación"):
                    self.assertIn(f"## {heading}", body, path)
                self.assertIn("cargo xtask ci", body, path)


if __name__ == "__main__":
    unittest.main()
