"""Check that the entry index reaches the section named in each task row."""

from pathlib import Path
import re
import unittest


ROOT = Path(__file__).resolve().parents[2]
DOCS = ROOT / "_docs"
LINK = re.compile(r"\[[^\]]*\]\(([^)]+)\)")


class DocumentationRoutes(unittest.TestCase):
    def test_standalone_checkout_routes_product_ui_to_its_source(self) -> None:
        entry = (ROOT / "AGENTS.md").read_text(encoding="utf-8")
        self.assertIn("@AGENTS.md", (ROOT / "CLAUDE.md").read_text(encoding="utf-8").splitlines())
        source = "workflow/skills/kontor-product-ux/SKILL.md"
        self.assertIn(source, LINK.findall(entry))
        self.assertIn("name: kontor-product-ux", (ROOT / source).read_text(encoding="utf-8").splitlines())

    def test_single_root_and_local_destinations(self) -> None:
        self.assertFalse((ROOT / "docs").exists())
        index = (DOCS / "index.md").read_text(encoding="utf-8")
        for target in LINK.findall(index):
            with self.subTest(target=target):
                path, _, anchor = target.partition("#")
                guide = DOCS / path
                self.assertTrue(guide.is_file())
                if anchor:
                    headings = re.findall(
                        r"^#{1,6} (.+)$", guide.read_text(encoding="utf-8"), re.MULTILINE
                    )
                    slugs = {
                        re.sub(r"[^\w -]", "", heading.lower()).replace(" ", "-")
                        for heading in headings
                    }
                    self.assertIn(anchor, slugs)

    def test_each_category_routes_every_direct_document_once(self) -> None:
        index = (DOCS / "index.md").read_text(encoding="utf-8")
        for category in ("architecture", "audits", "operations", "plans", "reference", "reports"):
            with self.subTest(category=category):
                path = DOCS / category / "index.md"
                self.assertIn(f"]({category}/index.md)", index)
                contents = path.read_text(encoding="utf-8")
                self.assertIn("When to Load", contents)
                for guide in path.parent.glob("*.md"):
                    if guide != path:
                        self.assertEqual(contents.count(f"]({guide.name})"), 1, guide)
                for link in LINK.findall(contents):
                    if not link.startswith(("https://", "http://", "#")):
                        self.assertTrue((path.parent / link.split("#")[0]).exists(), link)

    def test_routine_lookup_uses_sections_and_skips_archives(self) -> None:
        index = (DOCS / "index.md").read_text(encoding="utf-8")
        routine, _ = index.split("## Load only for a specific investigation")
        for target in LINK.findall(routine):
            self.assertFalse(target.startswith(("evidence/", "reports/", "audits/")))
            if target.split("#")[0] in {"CONFIGURATION.md", "WORKFLOW.md", "GLOSSARY.md"}:
                self.assertIn("#", target)
