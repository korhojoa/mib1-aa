#!/usr/bin/env python3
"""Host contracts for the actual unit launcher; no receiver or device runs."""

import os
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path

LAUNCHER = Path(__file__).resolve().parents[1] / "unit/start-android-auto.sh"
TARGET = "armv7-unknown-nto-qnx650vfpd16"


class LaunchTests(unittest.TestCase):
    def setUp(self):
        self.temporary = tempfile.TemporaryDirectory(prefix="unit-launch-")
        self.addCleanup(self.temporary.cleanup)
        self.root = Path(self.temporary.name) / "source with spaces"
        self.root.mkdir()
        self.launcher = self.root / "start-android-auto.sh"
        shutil.copyfile(LAUNCHER, self.launcher)
        self.binary = self.root / "mib1-aa"
        self.binary.write_text(
            '#!/bin/sh\n{ echo "$$"; echo "$#"; echo "$1"; echo "$2"; '
            'echo "${AA_SCREEN-unset}"; echo "${AA_NAV-unset}"; '
            'echo "$LD_PRELOAD"; } > "$AA_TEST_OUT"\n'
            "echo discarded-output\nexit 37\n",
            encoding="ascii",
        )
        self.binary.chmod(0o755)
        self.usb = self.root / "USB stack; never execute"
        self.usb.touch()
        self.output = self.root / "observed"
        self.env = dict(os.environ)
        for key in list(self.env):
            if key.startswith("AA_"):
                del self.env[key]
        self.env.update(AA_TEST_OUT=str(self.output), AA_USB=str(self.usb))
        self.proof()

    def proof(self, target=TARGET, features=""):
        checksum = (
            subprocess.check_output(
                ["cksum"], input=self.binary.read_bytes(), text=False
            )
            .decode("ascii")
            .split()
        )
        self.binary.with_suffix(".build-info").write_text(
            f"target={target}\nfeatures={features}\nimage=sha256:{'a' * 64}\n"
            f"cksum={checksum[0]}\nbytes={checksum[1]}\n",
            encoding="ascii",
        )

    def run_launcher(self, *args):
        return subprocess.run(
            ["sh", str(self.launcher), *args],
            env=self.env,
            capture_output=True,
            text=True,
            timeout=3,
            check=False,
        )

    def test_without_cksum_the_byte_count_still_gates(self):
        # The first-generation unit has no cksum: a PATH with only wc and sh
        # must still run the receiver, and a size change must still refuse.
        tools = self.root / "tools"
        tools.mkdir()
        for name in ("sh", "wc", "cat"):
            found = shutil.which(name)
            self.assertIsNotNone(found, name)
            (tools / name).symlink_to(str(found))
        self.env["PATH"] = str(tools)
        self.assertEqual(self.run_launcher().returncode, 37)
        self.assertTrue(self.output.exists())
        self.output.unlink()
        with self.binary.open("a", encoding="ascii") as stream:
            stream.write("\n")
        result = self.run_launcher()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("size differs", result.stderr)
        self.assertFalse(self.output.exists())

    def test_check_never_executes_binary_or_configuration(self):
        (self.root / "vehicle.env").write_text(
            'echo forbidden > "$AA_TEST_OUT"\n', encoding="ascii"
        )
        result = self.run_launcher("--check", "--project")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn("preflight OK", result.stdout)
        self.assertFalse(self.output.exists())

    def test_exec_preserves_pid_status_and_quoted_argv_without_enabling_hmi(self):
        (self.root / "vehicle.env").write_text("export AA_NAV=1\n", encoding="ascii")
        with subprocess.Popen(
            ["sh", str(self.launcher), "--project", str(self.usb)],
            env=self.env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        ) as process:
            stdout, stderr = process.communicate(timeout=3)
            self.assertEqual(process.returncode, 37, stderr)
            self.assertEqual(
                self.output.read_text().splitlines(),
                [
                    str(process.pid),
                    "2",
                    "--project",
                    str(self.usb),
                    "unset",
                    "1",
                    "/lib/libecpp-ne.so.4",
                ],
            )
            self.assertNotIn("discarded-output", stdout)

    def test_generic_unit_target_is_accepted_like_d16(self):
        # The generic target is a unit target once the build's Tegra 2
        # instruction check staged it (the D16 target remains the goal).
        self.proof("armv7-unknown-nto-qnx650", "")
        self.assertEqual(self.run_launcher().returncode, 37)
        self.assertTrue(self.output.exists())

    def test_extra_features_and_other_targets_refuse_even_with_correct_bytes(self):
        for target, features in [
            (TARGET, "extra"),
            ("armv7-unknown-linux-gnueabihf", ""),
        ]:
            with self.subTest(target=target, features=features):
                self.proof(target, features)
                self.assertNotEqual(self.run_launcher().returncode, 0)
                self.assertFalse(self.output.exists())

    def test_missing_proof_tampered_product_and_extra_record_refuse(self):
        proof = self.binary.with_suffix(".build-info")
        proof.unlink()
        self.assertNotEqual(self.run_launcher().returncode, 0)
        self.proof()
        self.binary.write_text("#!/bin/sh\nexit 0\n", encoding="ascii")
        self.assertNotEqual(self.run_launcher().returncode, 0)
        self.proof()
        with proof.open("a", encoding="ascii") as stream:
            stream.write("target=other\n")
        self.assertNotEqual(self.run_launcher().returncode, 0)
        self.assertFalse(self.output.exists())

    def test_nonexecutable_binary_and_missing_usb_fail_without_copy(self):
        self.binary.chmod(0o644)
        self.assertIn("no RAM copy", self.run_launcher().stderr)
        self.binary.chmod(0o755)
        self.usb.unlink()
        self.assertIn("USB stack does not exist", self.run_launcher().stderr)
        self.assertFalse(self.output.exists())

    def test_bad_config_and_symlink_refuse_before_execution(self):
        config = self.root / "vehicle.env"
        config.write_text("if then\n", encoding="ascii")
        self.assertNotEqual(self.run_launcher().returncode, 0)
        config.unlink()
        config.symlink_to(self.root / "absent")
        self.assertNotEqual(self.run_launcher().returncode, 0)
        self.assertFalse(self.output.exists())


if __name__ == "__main__":
    unittest.main()
