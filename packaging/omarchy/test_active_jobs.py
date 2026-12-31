"""Exercise the actual tray model without a running bar."""
import json
from pathlib import Path
import subprocess
import unittest


class JobStatus(unittest.TestCase):
    def test_only_running_and_stopping_are_active(self):
        source = (Path(__file__).parent / "io.github.dandiccf.cirrove/Model.js").read_text()
        probe = """
        const jobs = ["stopped", "failed", "succeeded", "running", "stopping"].map(state => ({state}))
        console.log(JSON.stringify(classifyAccount({jobs}).activeJobs))
        """
        result = subprocess.check_output(["node", "-e", source.replace(".pragma library", "") + probe])
        self.assertEqual(json.loads(result), 2)


if __name__ == "__main__":
    unittest.main()
