#!/usr/bin/env python3
"""Check extract-repo.py's manifest rewriting and its repository list."""

from __future__ import annotations

import contextlib
import importlib.util
import io
import pathlib
import re
import shutil
import subprocess
import tempfile
import textwrap
import tomllib
import unittest
import unittest.mock
import urllib.error

ROOT = pathlib.Path(__file__).resolve().parents[1]
CRATES_IO_NAME_LIMIT = 64
SPEC = importlib.util.spec_from_file_location("extract_repo", ROOT / "scripts" / "extract-repo.py")
extract_repo = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(extract_repo)


def rewrite(manifest: str, moving: set[str]) -> tuple[str, set[str], list[str]]:
    with tempfile.TemporaryDirectory() as tmp:
        path = pathlib.Path(tmp) / "crate" / "Cargo.toml"
        path.parent.mkdir()
        path.write_text(textwrap.dedent(manifest))
        used: set[str] = set()
        with unittest.mock.patch.object(extract_repo, "published", return_value=True):
            warnings = extract_repo.rewrite_manifest(path, moving, used)
        return path.read_text(), used, warnings


class ReleaseConfig(unittest.TestCase):
    def test_release_filter_accepts_breaking_markers(self) -> None:
        settings = tomllib.loads(extract_repo.RELEASE_PLZ)
        rule = re.compile(settings["workspace"]["release_commits"])
        cases = {
            "feat!: replace the API": True,
            "fix!: correct the API": True,
            "feat(chip)!: replace the API": True,
            "fix(chip): correct the behavior": True,
            "revert: restore the previous behavior": True,
            "ci(release): update the process": False,
            "chore: release": False,
            "featx: typo": False,
            "fix(chip) without a colon": False,
        }
        for title, releases in cases.items():
            with self.subTest(title=title):
                self.assertEqual(bool(rule.match(title)), releases)


class UnreleasedSiblings(unittest.TestCase):
    def test_a_registry_dependency_still_in_this_workspace_is_a_candidate(self) -> None:
        with tempfile.TemporaryDirectory() as tmp, tempfile.TemporaryDirectory() as workspace:
            # A stand-in for this workspace, so the test does not depend on
            # which crates have not left it yet.
            for name in ("emu198x-atari-gtia", "emu198x-mos-6502"):
                crate = pathlib.Path(workspace) / "crates" / name
                crate.mkdir(parents=True)
                (crate / "Cargo.toml").write_text("")
            manifest = pathlib.Path(tmp) / "crates" / "emu198x-atari-antic" / "Cargo.toml"
            manifest.parent.mkdir(parents=True)
            manifest.write_text(textwrap.dedent(
                """\
                [dependencies]
                emu198x-atari-gtia = "0.1.0"
                emu198x-mos-6502 = { version = "0.6.0", features = [] }
                serde = { workspace = true }
                not-a-crate-here = "1"
                """
            ))
            with unittest.mock.patch.object(extract_repo, "ROOT", pathlib.Path(workspace)):
                siblings = extract_repo.unreleased_siblings(pathlib.Path(tmp))
            self.assertEqual(siblings, {"emu198x-atari-gtia", "emu198x-mos-6502"})


class UnorderedDevDependencies(unittest.TestCase):
    def write(self, root: pathlib.Path, name: str, body: str) -> None:
        crate = root / "crates" / name
        crate.mkdir(parents=True)
        (crate / "Cargo.toml").write_text(f'[package]\nname = "{name}"\n' + textwrap.dedent(body))

    def test_a_versioned_dev_dependency_on_an_unneeded_sibling_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            self.write(root, "common", """\
                [dev-dependencies]
                drive = { path = "../drive", version = "0.54.0" }
                """)
            self.write(root, "drive", "")
            self.assertEqual(extract_repo.unordered_dev_dependencies(root), ["common -> drive"])

    def test_path_only_or_already_needed_siblings_are_fine(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            self.write(root, "runtime", """\
                [dependencies]
                common = { path = "../common", version = "0.54.0" }
                [dev-dependencies]
                common = { path = "../common", version = "0.54.0", features = ["test-support"] }
                game-gear = { path = "../game-gear" }
                serde_json = { workspace = true }
                """)
            self.write(root, "common", "")
            self.write(root, "game-gear", "")
            self.assertEqual(extract_repo.unordered_dev_dependencies(root), [])


class VerificationMode(unittest.TestCase):
    def check(self, registry_has_helper: bool) -> tuple[str, list[tuple[str, ...]]]:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            crate = root / "crates/emu198x-test-skip"
            crate.mkdir(parents=True)
            (crate / "Cargo.toml").write_text('[package]\nversion = "0.1.0"\n')
            output = io.StringIO()
            with (
                contextlib.redirect_stdout(output),
                unittest.mock.patch.object(extract_repo, "ROOT", root),
                unittest.mock.patch.object(extract_repo, "published", return_value=registry_has_helper),
                unittest.mock.patch.object(extract_repo, "run") as run,
            ):
                extract_repo.verify(root / "extracted")
            return output.getvalue(), [call.args for call in run.call_args_list]

    def test_local_checks_are_labelled_and_skip_publication_dry_run(self) -> None:
        output, commands = self.check(False)
        self.assertIn("emu198x-test-skip; not registry-only", output)
        self.assertEqual([args[1] for args in commands], ["fmt", "clippy", "test"])
        self.assertIn("--config", commands[-1])

    def test_checks_without_local_overrides_attempt_publication_dry_run(self) -> None:
        output, commands = self.check(True)
        self.assertIn("no temporary path overrides", output)
        self.assertEqual(commands[-1], ("cargo", "publish", "--dry-run", "--workspace"))


class RewriteManifest(unittest.TestCase):
    def test_a_dependency_left_behind_comes_from_the_registry(self) -> None:
        text, _, _ = rewrite(
            """\
            [package]
            name = "a"
            version = "0.1.0"

            [dependencies]
            b = { path = "../b", version = "0.3.0" }
            c = { path = "../c", version = "0.2.0", features = ["x"] }
            """,
            moving={"a"},
        )
        self.assertIn('b = "0.3.0"\n', text)
        self.assertIn('c = { version = "0.2.0", features = ["x"] }\n', text)
        self.assertNotIn("path", text)

    def test_a_dependency_moving_with_it_stays_a_path(self) -> None:
        text, _, _ = rewrite(
            """\
            [package]
            name = "a"
            version = "0.1.0"

            [dependencies]
            b = { path = "../b", version = "0.3.0" }
            """,
            moving={"a", "b"},
        )
        self.assertIn('b = { path = "../b", version = "0.3.0" }', text)

    def test_the_test_helper_takes_its_registry_requirement_and_loses_its_comment(self) -> None:
        text, used, _ = rewrite(
            """\
            [package]
            name = "a"
            version = "0.1.0"

            [dev-dependencies]
            # Path-only on purpose, while the helper is unpublished.
            emu198x-test-skip = { path = "../emu198x-test-skip" }
            serde_json = { workspace = true }
            """,
            moving={"a"},
        )
        self.assertIn('[dev-dependencies]\nemu198x-test-skip = "0.1"\n', text)
        self.assertNotIn("unpublished", text)
        self.assertEqual(used, {"serde_json"})

    def test_workspace_dependencies_are_recognized_in_each_cargo_spelling(self) -> None:
        _, used, _ = rewrite(
            """\
            [package]
            name = "a"
            version = "0.1.0"
            edition.workspace = true

            [dependencies]
            serde.workspace = true
            inline = { features = ["derive"], workspace = true }
            ordinary = "1"

            [build-dependencies.build-helper]
            workspace = true

            [target.'cfg(unix)'.dev-dependencies]
            unix-helper.workspace = true
            """,
            moving={"a"},
        )
        self.assertEqual(used, {"serde", "inline", "build-helper", "unix-helper"})

    def test_an_unpublished_version_is_reported(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            path = pathlib.Path(tmp) / "a" / "Cargo.toml"
            path.parent.mkdir()
            path.write_text('[package]\nversion = "0.1.0"\n\n[dependencies]\nb = { path = "../b", version = "9.9.9" }\n')
            with unittest.mock.patch.object(extract_repo, "published", return_value=False):
                warnings = extract_repo.rewrite_manifest(path, {"a"}, set())
        self.assertEqual(warnings, ["a: b 9.9.9 is not on crates.io yet"])

    def test_a_suite_versioned_crate_cannot_move(self) -> None:
        with self.assertRaises(SystemExit):
            rewrite('[package]\nname = "a"\nversion.workspace = true\n', moving={"a"})

    def test_an_unpublishable_crate_cannot_move(self) -> None:
        with self.assertRaises(SystemExit):
            rewrite('[package]\nname = "a"\nversion = "0.1.0"\npublish = false\n', moving={"a"})


class WorkspaceDependencies(unittest.TestCase):
    def test_a_crate_left_behind_becomes_a_registry_version(self) -> None:
        # A system family inherits emu198x-shell from this workspace, where
        # it is a path that won't exist in the family's repository.
        self.assertEqual(
            extract_repo.registry_spec(
                "emu198x-shell", '{ path = "crates/emu198x-shell", version = "0.44.2" }'
            ),
            '"0.44.2"',
        )
        self.assertEqual(
            extract_repo.registry_spec(
                "emu198x-ui",
                '{ path = "crates/emu198x-ui", version = "0.46.2", default-features = false }',
            ),
            '{ version = "0.46.2", default-features = false }',
        )

    def test_a_crate_that_moves_too_stays_a_path(self) -> None:
        # The platform crates leave together, and the UI and the video crate
        # inherit the shell.
        spec = '{ path = "crates/emu198x-shell", version = "0.44.9" }'
        self.assertEqual(
            extract_repo.registry_spec("emu198x-shell", spec, {"emu198x-shell"}), spec
        )
        self.assertEqual(
            extract_repo.registry_spec("emu198x-shell", spec, {"emu198x-ui"}), '"0.44.9"'
        )
        with unittest.mock.patch.object(extract_repo, "published") as published:
            warnings = extract_repo.inherited_registry_warnings(
                {"emu198x-shell": spec}, {"emu198x-shell"}, {"emu198x-shell"},
            )
        published.assert_not_called()
        self.assertEqual(warnings, [])

    def test_a_registry_dependency_is_left_alone(self) -> None:
        for spec in ('"1"', '{ version = "1", features = ["derive"] }'):
            self.assertEqual(extract_repo.registry_spec("serde", spec), spec)

    def test_an_inherited_path_reports_its_exact_registry_version_without_rewriting_it(self) -> None:
        specs = {
            "shell": '{ path = "crates/emu198x-shell", package = "emu198x-shell", version = "0.44.4" }',
            "unused": '{ path = "crates/unused", version = "0.1.0" }',
            "serde": '"1"',
            "range": '{ path = "crates/range", version = ">=0.1, <0.2" }',
        }
        with unittest.mock.patch.object(extract_repo, "published", return_value=False) as published:
            warnings = extract_repo.inherited_registry_warnings(specs, {"shell", "serde", "range"})
        published.assert_called_once_with("emu198x-shell", "0.44.4")
        self.assertEqual(warnings, [
            "workspace dependency shell (emu198x-shell): exact crates.io version "
            "0.44.4 was not found; Cargo may still resolve a compatible version"
        ])
        self.assertEqual(
            extract_repo.registry_spec("shell", specs["shell"]),
            '{ package = "emu198x-shell", version = "0.44.4" }',
        )

    def test_a_registry_outage_does_not_mean_the_inherited_version_is_missing(self) -> None:
        spec = '{ path = "crates/emu198x-shell", version = "0.44.4" }'
        error = urllib.error.HTTPError("https://crates.io", 503, "unavailable", {}, None)
        with unittest.mock.patch.object(extract_repo.urllib.request, "urlopen", side_effect=error):
            warnings = extract_repo.inherited_registry_warnings(
                {"emu198x-shell": spec}, {"emu198x-shell"},
            )
        self.assertEqual(warnings, [
            "workspace dependency emu198x-shell: could not check crates.io for emu198x-shell 0.44.4"
        ])

    def test_a_path_without_a_version_cannot_move(self) -> None:
        with self.assertRaises(SystemExit):
            extract_repo.registry_spec("x", '{ path = "crates/x" }')


class GeneratedCi(unittest.TestCase):
    def ci(self, deps: set[str]) -> str:
        with tempfile.TemporaryDirectory() as tmp, unittest.mock.patch.object(
            extract_repo,
            "workspace_dependencies",
            return_value={"emu198x-shell": '"0.44.2"', "serde": '"1"'},
        ):
            target = pathlib.Path(tmp)
            extract_repo.skeleton(
                {"name": "test-family", "summary": "fixture", "coverage_floor": 70},
                target,
                ["test-crate"],
                deps,
            )
            return (target / ".github/workflows/ci.yml").read_text()

    def test_a_repository_on_the_shell_installs_its_linux_packages(self) -> None:
        # The ColecoVision's first CI run failed to build alsa-sys and
        # libudev-sys without these.
        self.assertIn(
            "linux-packages: pkg-config libasound2-dev libudev-dev",
            self.ci({"emu198x-shell", "serde"}),
        )

    def test_a_chip_without_the_shell_installs_nothing(self) -> None:
        self.assertNotIn("linux-packages", self.ci({"serde"}))

    def test_a_crate_whose_features_nothing_enables_tests_them_all(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = pathlib.Path(tmp)
            extract_repo.skeleton(
                {"name": "test-family", "summary": "fixture", "coverage_floor": 70, "all_features": True},
                target,
                ["test-crate"],
                {"serde"},
            )
            self.assertIn("all-features: true", (target / ".github/workflows/ci.yml").read_text())
        self.assertNotIn("all-features", self.ci({"serde"}))


class CarriedAttributes(unittest.TestCase):
    RULES = textwrap.dedent(
        """\
        # Generated text is compared byte-for-byte.
        /crates/emu198x-moving/tests/golden/*.txt text eol=lf
        /crates/emu198x-staying/tests/golden/*.txt text eol=lf
        /test-data/moving/*.state binary
        /test-data/staying/*.state binary
        """
    )

    def carried(self, crates: list[str], data: list[str]) -> str | None:
        with tempfile.TemporaryDirectory() as tmp:
            root = pathlib.Path(tmp)
            (root / ".gitattributes").write_text(self.RULES)
            with unittest.mock.patch.object(extract_repo, "ROOT", root):
                return extract_repo.attributes(crates, data)

    def test_a_moving_crates_rules_go_with_it_and_no_others(self) -> None:
        carried = self.carried(["emu198x-moving"], [])
        self.assertIn("/crates/emu198x-moving/tests/golden/*.txt text eol=lf", carried)
        self.assertNotIn("emu198x-staying", carried)
        self.assertNotIn("test-data", carried)

    def test_a_carried_data_file_takes_the_rule_its_path_matches(self) -> None:
        carried = self.carried(["emu198x-other"], ["test-data/moving/boot.state"])
        self.assertIn("/test-data/moving/*.state binary", carried)
        self.assertNotIn("staying", carried)

    def test_a_carried_data_directory_takes_the_rules_inside_it(self) -> None:
        carried = self.carried(["emu198x-other"], ["test-data/moving"])
        self.assertIn("/test-data/moving/*.state binary", carried)
        self.assertNotIn("staying", carried)

    def test_a_directory_does_not_take_a_longer_named_neighbours_rules(self) -> None:
        self.assertIsNone(self.carried(["emu198x-other"], ["test-data/mov"]))

    def test_nothing_to_carry_writes_no_file(self) -> None:
        self.assertIsNone(self.carried(["emu198x-other"], ["test-data/other/x.bin"]))

    def test_every_queued_crates_rules_are_carried(self) -> None:
        repos = tomllib.loads((ROOT / "scripts" / "extract-repos.toml").read_text()).get("repo", [])
        rules = (ROOT / ".gitattributes").read_text().splitlines()
        for repo in repos:
            carried = extract_repo.attributes(repo["crates"], repo.get("data", [])) or ""
            for crate in repo["crates"]:
                for rule in rules:
                    if rule.lstrip("/").startswith(f"crates/{crate}/"):
                        with self.subTest(repo=repo["name"], rule=rule):
                            self.assertIn(rule, carried)
            for path in repo.get("data", []):
                for rule in rules:
                    if rule.lstrip("/").startswith(f"{path.rstrip('/')}/"):
                        with self.subTest(repo=repo["name"], rule=rule):
                            self.assertIn(rule, carried)


class GeneratedGuidance(unittest.TestCase):
    def test_extracted_guidance_requires_accuracy_without_banning_bus_shapes(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = pathlib.Path(tmp)
            extract_repo.skeleton(
                {"name": "test-extracted-cpu", "summary": "CPU fixture"},
                target,
                ["test-cpu"],
                set(),
            )
            guidance = (target / "AGENTS.md").read_text()
        self.assertNotRegex(guidance, r"(?i)no (?:bus trait|bus callback|method-call)")
        self.assertIn("cycle-accurate", guidance)
        self.assertIn("hardware signals and timing", guidance)


class NightlyWorkflow(unittest.TestCase):
    SINGLE = {"artifact": "harte-z80", "crate": "emu198x-zilog-z80", "test": "single_step_tests",
              "env_var": "EMU198X_Z80_TOM_HARTE_DIR", "filter": "run_all"}
    FAMILY = {"artifact": "cpc-fixtures", "crates": ["emu198x-common-a", "emu198x-runtime-a"],
              "env_var": "EMU198X_A_DIR", "extra_env": {"EMU198X_A_ROM": "roms/a.rom"}}

    def test_a_job_that_names_its_tests_checks_how_many_it_found(self) -> None:
        corpus = {**self.SINGLE, "extra_args": "--exact one two", "expect_tests": 2}
        workflow = extract_repo.nightly_workflow({"name": "msx", "corpus": [corpus]})
        self.assertIn("-- --list --include-ignored --exact one two | grep -c ': test$'", workflow)
        self.assertIn('if [ "$found" != "2" ]; then', workflow)
        self.assertLess(workflow.index("selects 2 tests"), workflow.index("- name: Run harte-z80"))
        plain = extract_repo.nightly_workflow({"name": "msx", "corpus": [self.SINGLE]})
        self.assertNotIn("--list", plain)

    def test_a_checksum_list_is_checked_inside_the_unpacked_corpus(self) -> None:
        corpus = {**self.SINGLE, "checksums": "test-data/harte-z80.sha256"}
        workflow = extract_repo.nightly_workflow({"name": "msx", "corpus": [corpus]})
        check = "(cd 'harte-z80' && sha256sum -c \"${GITHUB_WORKSPACE}/test-data/harte-z80.sha256\")"
        self.assertIn(check, workflow)
        self.assertLess(workflow.index("tar --zstd -xf"), workflow.index(check))
        self.assertLess(workflow.index(check), workflow.index("- name: Run harte-z80"))
        bare = extract_repo.nightly_workflow({"name": "msx", "corpus": [{**corpus, "bare": True}]})
        self.assertLess(bare.index("-C 'harte-z80'"), bare.index(check))
        plain = extract_repo.nightly_workflow({"name": "msx", "corpus": [self.SINGLE]})
        self.assertNotIn("${GITHUB_WORKSPACE}", plain)

    def test_a_bare_tarball_unpacks_into_a_directory_named_for_it(self) -> None:
        corpus = {**self.SINGLE, "bare": True}
        workflow = extract_repo.nightly_workflow({"name": "msx", "corpus": [corpus]})
        artifact = corpus["artifact"]
        self.assertIn(f"mkdir -p '{artifact}'", workflow)
        self.assertIn(f"tar --zstd -xf '{artifact}.tar.zst' -C '{artifact}'", workflow)
        plain = extract_repo.nightly_workflow({"name": "msx", "corpus": [self.SINGLE]})
        self.assertNotIn(" -C ", plain)

    def test_a_single_test_job_runs_that_target_and_filter(self) -> None:
        workflow = extract_repo.nightly_workflow({"name": "zilog-z80", "corpus": [self.SINGLE]})
        self.assertIn(
            "cargo test --release -p emu198x-zilog-z80 --test single_step_tests run_all"
            " -- --include-ignored --nocapture",
            workflow,
        )

    def test_a_family_job_runs_every_test_in_its_crates(self) -> None:
        workflow = extract_repo.nightly_workflow({"name": "amstrad-cpc", "corpus": [self.FAMILY]})
        self.assertIn(
            "cargo test --release -p emu198x-common-a -p emu198x-runtime-a"
            " -- --include-ignored --nocapture",
            workflow,
        )
        self.assertNotIn("--test ", workflow)
        self.assertIn('EMU198X_A_ROM=$(pwd)/cpc-fixtures/roms/a.rom', workflow)

    def test_a_family_on_the_shell_installs_its_linux_packages(self) -> None:
        workflow = extract_repo.nightly_workflow({"name": "amstrad-cpc", "corpus": [self.FAMILY]}, {"emu198x-shell"})
        self.assertIn(f"apt-get install -y {extract_repo.SHELL_LINUX_PACKAGES}", workflow)
        self.assertLess(workflow.index("apt-get install"), workflow.index("Provision corpus"))

    def test_a_corpus_without_a_root_variable_exports_only_its_paths(self) -> None:
        family = {k: v for k, v in self.FAMILY.items() if k != "env_var"}
        workflow = extract_repo.nightly_workflow({"name": "amstrad-cpc", "corpus": [family]})
        self.assertIn('EMU198X_A_ROM=$(pwd)/cpc-fixtures/roms/a.rom', workflow)
        self.assertNotIn("EMU198X_A_DIR", workflow)

    def test_several_paths_share_one_redirect(self) -> None:
        workflow = extract_repo.nightly_workflow({"name": "amstrad-cpc", "corpus": [self.FAMILY]})
        self.assertEqual(workflow.count('>> "$GITHUB_ENV"'), 1)
        self.assertIn('          {\n            echo "EMU198X_A_DIR=', workflow)

    def test_a_single_path_keeps_its_own_redirect(self) -> None:
        workflow = extract_repo.nightly_workflow({"name": "zilog-z80", "corpus": [self.SINGLE]})
        self.assertIn('echo "EMU198X_Z80_TOM_HARTE_DIR=$(pwd)/harte-z80" >> "$GITHUB_ENV"', workflow)

    def test_a_chip_nightly_installs_nothing(self) -> None:
        self.assertNotIn("apt-get", extract_repo.nightly_workflow({"name": "zilog-z80", "corpus": [self.SINGLE]}))


class HandWrittenWorkflows(unittest.TestCase):
    CORPUS = {"artifact": "a", "crate": "c", "test": "t"}

    def entry(self, tmp: pathlib.Path, names: list[str], **extra: object) -> dict:
        paths = []
        for name in names:
            source = tmp / name
            source.parent.mkdir(parents=True, exist_ok=True)
            source.write_text("name: by hand\n# kept: ${{ exactly }}\r\n")
            # An absolute path stands for itself when joined onto ROOT.
            paths.append(str(source))
        return {"name": "test-family", "summary": "fixture", "workflows": paths, **extra}

    def generate(self, entry: dict) -> pathlib.Path:
        target = pathlib.Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, target)
        extract_repo.skeleton(entry, target, ["test-crate"], {"serde"})
        return target

    def test_a_hand_written_workflow_is_copied_verbatim(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            entry = self.entry(pathlib.Path(tmp), ["sub/firmware-boot.yml"])
            target = self.generate(entry)
            source = pathlib.Path(tmp) / "sub/firmware-boot.yml"
            copied = target / ".github/workflows/firmware-boot.yml"
            self.assertEqual(copied.read_bytes(), source.read_bytes())

    def test_a_hand_written_nightly_sits_beside_the_generated_ones(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            target = self.generate(self.entry(pathlib.Path(tmp), ["nightly-accuracy.yml"]))
            self.assertTrue((target / ".github/workflows/nightly-accuracy.yml").is_file())
            self.assertTrue((target / ".github/workflows/ci.yml").is_file())

    def test_a_name_the_generator_writes_is_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            for name in ("ci.yml", "release-plz.yml"):
                with self.subTest(name=name), self.assertRaises(SystemExit):
                    extract_repo.hand_written_workflows(self.entry(pathlib.Path(tmp), [name]))

    def test_nightly_is_refused_only_beside_a_corpus(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            entry = self.entry(pathlib.Path(tmp), ["nightly-accuracy.yml"])
            self.assertEqual(list(extract_repo.hand_written_workflows(entry)), ["nightly-accuracy.yml"])
            entry["corpus"] = [self.CORPUS]
            with self.assertRaises(SystemExit):
                extract_repo.hand_written_workflows(entry)

    def test_two_files_with_one_name_are_refused(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            entry = self.entry(pathlib.Path(tmp), ["a/x.yml", "b/x.yml"])
            with self.assertRaises(SystemExit):
                extract_repo.hand_written_workflows(entry)

    def test_a_missing_file_is_refused(self) -> None:
        with self.assertRaises(SystemExit):
            extract_repo.hand_written_workflows(
                {"name": "t", "workflows": ["scripts/extract/no-such-family/missing.yml"]}
            )

    def test_an_entry_without_the_key_writes_only_the_generated_workflows(self) -> None:
        target = self.generate({"name": "test-family", "summary": "fixture"})
        names = sorted(path.name for path in (target / ".github/workflows").iterdir())
        self.assertEqual(names, sorted(extract_repo.GENERATED_WORKFLOWS))
        self.assertEqual(extract_repo.hand_written_workflows({"name": "t"}), {})


class RepositoryList(unittest.TestCase):
    """Every listed crate must be able to move today."""

    repos = tomllib.loads(extract_repo.CONFIG.read_text()).get("repo", [])

    def test_names_are_unique(self) -> None:
        names = [repo["name"] for repo in self.repos]
        self.assertEqual(len(names), len(set(names)))

    def test_every_crate_is_published_prefixed_and_independently_versioned(self) -> None:
        for repo in self.repos:
            for crate in repo["crates"]:
                with self.subTest(crate=crate):
                    manifest = (ROOT / "crates" / crate / "Cargo.toml").read_text()
                    self.assertTrue(crate.startswith("emu198x-"))
                    # crates.io rejects longer names; see crate-naming.md.
                    self.assertLessEqual(len(crate), CRATES_IO_NAME_LIMIT)
                    self.assertRegex(manifest, r'(?m)^version = "')
                    self.assertNotRegex(manifest, r"(?m)^publish\s*=\s*false")

    def test_every_carried_data_path_exists(self) -> None:
        for repo in self.repos:
            for data in repo.get("data", []):
                with self.subTest(data=data):
                    self.assertTrue((ROOT / data).exists())

    def test_every_history_path_has_history(self) -> None:
        # CI's checkout is shallow, so there is no history to look in; the
        # extraction itself refuses a history path with no commits.
        shallow = subprocess.run(
            ["git", "rev-parse", "--is-shallow-repository"],
            cwd=ROOT, capture_output=True, text=True, check=True,
        ).stdout.strip()
        if shallow == "true":
            self.skipTest("shallow checkout")
        for repo in self.repos:
            for path in repo.get("history", []):
                with self.subTest(path=path):
                    log = subprocess.run(
                        ["git", "log", "-1", "--format=%H", "--", path],
                        cwd=ROOT, capture_output=True, text=True, check=True,
                    ).stdout
                    self.assertTrue(log.strip(), f"no commits touch {path}")

    def test_every_corpus_job_names_a_test_its_crate_has(self) -> None:
        for repo in self.repos:
            for corpus in repo.get("corpus", []):
                with self.subTest(corpus=corpus["artifact"]):
                    if "test" not in corpus:
                        # A whole-crate run: every crate it names must move.
                        self.assertTrue(corpus["crates"])
                        for crate in corpus["crates"]:
                            self.assertIn(crate, repo["crates"])
                        continue
                    self.assertIn(corpus["crate"], repo["crates"])
                    if "checksums" in corpus:
                        # The list must travel with the crates it guards.
                        self.assertIn(corpus["checksums"], repo.get("data", []))
                        self.assertTrue((ROOT / corpus["checksums"]).is_file())
                    test = ROOT / "crates" / corpus["crate"] / "tests" / f"{corpus['test']}.rs"
                    self.assertTrue(test.exists(), test)
                    if corpus.get("filter"):
                        self.assertRegex(test.read_text(), rf"fn {re.escape(corpus['filter'])}\b")


if __name__ == "__main__":
    unittest.main()
