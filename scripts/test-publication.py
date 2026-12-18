"""Offline checks for public repository links and automation."""
import json
import re
import unittest
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]
REPO = "https://github.com/ERamaM/codex_dynamic_workflows"
WORKFLOWS = ROOT / ".github/workflows"


class PublicationTests(unittest.TestCase):
    def test_badges_target_existing_workflows(self):
        readme = (ROOT / "README.md").read_text(encoding="utf-8")
        for name in ("ci", "codeql", "secrets", "coverage"):
            self.assertTrue((WORKFLOWS / f"{name}.yml").is_file(), name)
            url = f"{REPO}/actions/workflows/{name}.yml"
            self.assertIn(f"{url}/badge.svg?branch=main)]({url})", readme)

    def test_workflows_pin_dependencies(self):
        for workflow in WORKFLOWS.glob("*.yml"):
            source = workflow.read_text(encoding="utf-8")
            self.assertNotIn("pull_request_target:", source)
            for action in re.findall(r"uses:\s+(\S+)", source):
                self.assertRegex(action, r"@[0-9a-f]{40}$", workflow.name)

    def test_main_ruleset(self):
        ruleset = json.loads((ROOT / ".github/main-ruleset.json").read_text())
        self.assertEqual(ruleset["conditions"]["ref_name"]["include"], ["refs/heads/main"])
        rules = {rule["type"]: rule for rule in ruleset["rules"]}
        for required in ("deletion", "non_fast_forward", "pull_request"):
            self.assertIn(required, rules)
        tools = rules["code_scanning"]["parameters"]["code_scanning_tools"]
        self.assertEqual([tool["tool"] for tool in tools], ["CodeQL"])

    def test_codeql_languages(self):
        source = (WORKFLOWS / "codeql.yml").read_text(encoding="utf-8")
        languages = re.search(r"language: \[(.*?)\]", source)
        self.assertIsNotNone(languages)
        self.assertEqual({s.strip() for s in languages[1].split(",")},
                         {"rust", "actions", "python", "javascript-typescript"})


if __name__ == "__main__":
    unittest.main()
