"""Availability shown for a cached revision that has no durable protection."""
import importlib.util
from pathlib import Path
import sys
import unittest


def load(name, path):
    spec = importlib.util.spec_from_file_location(name, Path(__file__).parent / path)
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


strata = load("cirrove_provider", "../strata/cirrove-provider.py")
folio = load("cirrove_folio", "cirrove-folio.py")


class TemporaryCache(unittest.TestCase):
    state = dict(kind="file", pinned="direct", size=4, resident=4, cached_only=True)

    def test_no_kept_badge(self):
        self.assertIsNone(strata.badge(self.state))

    def test_temporary_details(self):
        self.assertEqual(folio.details(self.state, "en")[0][1], "Current version cached temporarily")
        self.assertEqual(folio.details(self.state, "de")[0][1], "Aktuelle Version vorübergehend gespeichert")


if __name__ == "__main__":
    unittest.main()
