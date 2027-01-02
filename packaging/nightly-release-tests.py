#!/usr/bin/env python3
"""Local regression checks for VectorCraft nightly workflow and signing-policy contracts."""
import copy
from decimal import Decimal
import http.client
import io
import json
import os
from pathlib import Path
import re
import sys
import tempfile
import textwrap
from types import SimpleNamespace
import unittest
from unittest import mock
import urllib.error

ROOT = Path(__file__).resolve().parents[1]
INSTALLED_POLICY = ROOT / ".github/nightly-signing-policy.json"


def security_bound_problem(maximum):
    """None when an accepted security-rating maximum is the reviewed whole A..E rating.

    Decimal, not float: "5.0000000000000001" rounds to 5.0 as a float, so the shared candidate
    contract would refuse a bound this suite had already accepted.
    """
    value = Decimal(maximum)
    if int(value) != value:
        return "the A..E bound is a whole rating"
    if not 1 <= value <= 5:
        return "the security bound stays A..E"
    return None

APP_NAME = "vectorcraft"
PRODUCER_WORKFLOW_NAME = "VectorCraft unsigned nightly"

NIGHTLY_PLATFORMS = ("windows-x86_64", "linux-x86_64", "macos-aarch64", "macos-x86_64")
# The pinned shared registry enables Windows, Linux and macOS for VectorCraft.
SIGNER_SECRETS = {
    "AZURE_CERT_PROFILE", "AZURE_CLIENT_ID", "AZURE_CLIENT_SECRET", "AZURE_SIGNING_ACCOUNT",
    "AZURE_SIGNING_ENDPOINT", "AZURE_TENANT_ID", "LINUX_SIGNING_KEY", "APPLE_CERTIFICATE",
    "APPLE_CERTIFICATE_PASSWORD", "APPLE_ID", "APPLE_PASSWORD", "APPLE_TEAM_ID", "KEYCHAIN_PASSWORD",
}
# Each platform's one trust field in policy v3, and the public stable identity it must name.
NIGHTLY_TRUST = {
    "windows-x86_64": ("publisher_subject",
                       "CN=Learning Machines Inc, O=Learning Machines Inc, L=Atlanta, S=Georgia, C=US"),
    "linux-x86_64": ("fingerprint", "2B76741B414AAD6CD33E631213A005C0B9D7C3ED"),
    "macos-aarch64": ("apple_team_id", "DJ6XS33FX8"),
    "macos-x86_64": ("apple_team_id", "DJ6XS33FX8"),
}

# Mirrors the storytold release-managers team (id 19837241) minus echelon-robot.
# Update by PR, in the caller and the policy, when the team changes.
RELEASE_MANAGERS = ["bflatastic", "dylanmtaylor", "echelon", "FredApps", "skylartaylor"]


def assert_nightly_serialization(source):
    """Fail closed unless this app's plain root concurrency block retains its contract."""
    lines = source.splitlines()
    roots = [index for index, line in enumerate(lines) if line.startswith("concurrency:")]
    if len(roots) != 1 or lines[roots[0]] != "concurrency:":
        raise ValueError("one plain root concurrency block is required")
    values = {}
    for line in lines[roots[0] + 1:]:
        if not line.strip() or line.lstrip().startswith("#"):
            continue
        if not line[0].isspace():
            break
        row = re.fullmatch(r"  (group|cancel-in-progress): (.+)", line)
        if row is None or row[1] in values:
            raise ValueError("malformed or duplicate nightly concurrency entry")
        # A trailing " #..." is a comment; any other '#' is not a value this contract has.
        value, _, _comment = row[2].partition(" #")
        if "#" in value:
            raise ValueError("malformed nightly concurrency entry")
        values[row[1]] = value.rstrip()
    if values != {"group": "vectorcraft-nightly-release", "cancel-in-progress": "false"}:
        raise ValueError("nightly serialization must use its stable group and no cancellation")


def caller_entries(lines, indent):
    """Split the callers' plain YAML block entries; refuse other forms at checked levels."""
    entries = {}
    children = None
    for line in lines:
        if children is not None and line.startswith(" " * (indent + 1)):
            children.append(line)
            continue
        row = re.fullmatch(r" " * indent + r"([A-Za-z0-9_-]+):(?: (.*))?", line)
        if row is None or row[1] in entries:
            raise ValueError("malformed or duplicate caller mapping entry")
        children = []
        entries[row[1]] = row[2], children
    return entries


def assert_caller_secrets(source, job_name, names):
    """Check the actual caller's root, job and secret blocks without a YAML dependency."""
    lines = [line for line in source.splitlines() if line.strip() and not line.lstrip().startswith("#")]
    root = caller_entries(lines, 0)
    job_marker, job_lines = root.pop("jobs", (None, []))
    jobs = caller_entries(job_lines, 2)
    if job_marker is not None or set(jobs) != {job_name} or jobs[job_name][0] is not None:
        raise ValueError("the caller must have one plain job block")
    job = caller_entries(jobs[job_name][1], 4)
    if "environment" in job or "environment" in root or "secrets" in root:
        raise ValueError("only the native callee may bind the environment")
    if names:
        if "secrets" not in job:
            raise ValueError("signer requires an explicit target-specific secret map")
        mode, secret_lines = job.pop("secrets")
        expected = {name: ("${{ secrets." + name + " }}", []) for name in names}
        if mode is not None or caller_entries(secret_lines, 6) != expected:
            raise ValueError("signer must forward exactly the reviewed same-name secret references")
    elif "secrets" in job:
        raise ValueError("unsigned caller must not pass secrets")
    for value, children in (*root.values(), *job.values()):
        outside_map = "\n".join([value or "", *children])
        # Scan all remaining text: quoted braces can appear before a secret reference.
        if re.search(r"(?im)(?:^\s*environment:)|(?:\bsecrets\b)", outside_map):
            raise ValueError("secret bindings belong only in the signer map")


def literal_off(condition):
    expression = " ".join(condition.split())
    if expression.startswith("${{") and expression.endswith("}}"):
        expression = expression[3:-2].strip()
    if expression == "false":
        return True
    if not expression.startswith("false && "):
        return False
    expression = re.sub(r"'(?:''|[^'])*'", "''", expression)
    depth = 0
    for token in re.findall(r"\(|\)|\|\|", expression):
        if token == "(":
            depth += 1
        elif token == ")":
            depth -= 1
            if depth < 0:
                return False
        elif depth == 0:
            return False
    return depth == 0


def job_conditions(jobs):
    """Each job-level `if:` as (block indicator or None, the whole expression YAML would read)."""
    lines = jobs.splitlines()
    found = []
    for index, line in enumerate(lines):
        head = re.fullmatch(r"    if:(?: (.*))?", line)
        if head is None:
            continue
        value = (head[1] or "").strip()
        continuation = []
        for follow in lines[index + 1:]:
            if follow.strip() and len(follow) - len(follow.lstrip(" ")) <= 4:
                break
            continuation.append(follow.strip())
        indicator = value if re.fullmatch(r"[>|][+-]?", value) else None
        parts = continuation if indicator else [value] + continuation
        found.append((indicator, " ".join(part for part in parts if part)))
    return found


def producer_platforms(source):
    """Read the one producer job's literal platform list; a narrow source guard, not YAML."""
    rows = re.findall(r"(?m)^      platforms: (.*)$", source)
    if len(rows) != 1:
        raise ValueError("exactly one producer platform list is required")
    literal = re.fullmatch(r"'(\[[^']*\])'", rows[0])
    if literal is None:
        raise ValueError("the platform list must be one single-quoted literal")
    platforms = json.loads(literal[1])
    if not isinstance(platforms, list) or json.dumps(platforms, separators=(",", ":")) != literal[1]:
        raise ValueError("the platform list must be compact JSON")
    if len(set(platforms)) != len(platforms) or not set(platforms) <= set(NIGHTLY_PLATFORMS):
        raise ValueError("platforms must be distinct known nightly targets")
    if "windows-x86_64" not in platforms:
        raise ValueError("the Windows row stays in the producer")
    if ("macos-aarch64" in platforms) != ("macos-x86_64" in platforms):
        raise ValueError("the producer must build both macOS architectures together")
    return platforms


def reviewed_manual_actors(caller_source, policy):
    """The one reviewed manual-actor list, identical in the producer caller and the policy."""
    rows = re.findall(r"(?m)^      manual-actors: '(\[[^']*\])'$", caller_source)
    if len(rows) != 1:
        raise ValueError("exactly one literal manual-actors list is required")
    caller = json.loads(rows[0])
    if caller != policy["manual_actors"]:
        raise ValueError("caller and policy must grant the same actors in the same order")
    if caller != RELEASE_MANAGERS:
        raise ValueError("manual actors must be exactly the reviewed release managers")
    if caller != sorted(caller, key=str.lower) or len({login.lower() for login in caller}) != len(caller):
        raise ValueError("manual actors must be distinct and sorted case-insensitively")
    if set(caller) & {login for login in policy["automatic_signer_actors"]}:
        raise ValueError("manual and automatic actors overlap")
    return caller


def caller_pin(name):
    return re.findall(r"(?m)^      tooling-revision: (\S+)$",
                      (ROOT / ".github/workflows" / name).read_text())[0]


class TrustedSourcePreparation(unittest.TestCase):
    def test_one_producer_and_one_signer_job_carry_every_platform(self):
        for name, job in (("nightly.yml", "unsigned"), ("nightly-sign.yml", "release")):
            jobs = (ROOT / ".github/workflows" / name).read_text().split("\njobs:\n", 1)[1]
            with self.subTest(workflow=name):
                self.assertEqual(re.findall(r"(?m)^  ([^\s#][^:]*):", jobs), [job],
                                 "a platform is a list entry, not a separately activatable job")
        signer = (ROOT / ".github/workflows/nightly-sign.yml").read_text()
        self.assertNotRegex(signer, r"(?m)^\s*platforms?:", "the release policy, not the caller, admits platforms")

    def test_malformed_or_narrowed_platform_lists_are_rejected(self):
        source = (ROOT / ".github/workflows/nightly.yml").read_text()
        current = "platforms: '[\"windows-x86_64\",\"linux-x86_64\",\"macos-aarch64\",\"macos-x86_64\"]'"
        self.assertIn(current, source)
        for new in ("platforms: '[\"linux-x86_64\"]'",
                    "platforms: '[\"linux-x86_64\",\"macos-aarch64\"]'",
                    "platforms: '[\"windows-x86_64\",\"linux-x86_64\",\"linux-x86_64\"]'",
                    "platforms: '[\"windows-x86_64\",\"macos-x86_64\"]'",
                    "platforms: '[\"windows-x86_64\",\"linux-arm64\"]'",
                    "platforms: '[\"windows-x86_64\", \"linux-x86_64\"]'",
                    "platforms: [\"windows-x86_64\",\"linux-x86_64\"]",
                    "platforms: ${{ vars.NIGHTLY_PLATFORMS }}",
                    "platforms: '{\"windows-x86_64\":1}'",
                    current + "\n      " + current):
            with self.subTest(change=new), self.assertRaises(ValueError):
                producer_platforms(source.replace(current, new))
        with self.assertRaises(ValueError):
            producer_platforms(source.replace("      " + current + "\n", ""))

    def test_continuation_lines_of_any_scalar_form_reach_the_guard_checks(self):
        for name in ("nightly.yml", "nightly-sign.yml"):
            source = (ROOT / ".github/workflows" / name).read_text()
            expected = NightlyEnabledCallers.GUARDS[name]
            guard = re.search(r"(?m)^    if: >-\n(?:      [^\n]*\n)+", source)[0]
            for replacement in (guard + "     || true\n", "    if: " + expected + "\n      || true\n"):
                jobs = source.replace(guard, replacement).split("\njobs:\n", 1)[1]
                with self.subTest(workflow=name, replacement=replacement[-30:]):
                    (indicator, expression), = job_conditions(jobs)
                    self.assertFalse(indicator == ">-" and " ".join(expression.split()) == expected)

    def test_dormancy_guard_rejects_activation_and_top_level_or(self):
        for condition in ("true", "vars.ENABLE_NIGHTLY", "false || true", "false && true || true",
                          "false && (true || true", "false && true) || true"):
            with self.subTest(condition=condition):
                self.assertFalse(literal_off(condition))
        self.assertTrue(literal_off("${{ false }}"))
        self.assertTrue(literal_off("false && (github.event_name == 'schedule' || github.event_name == 'workflow_dispatch')"))

    def test_nightly_triggers_and_schedule_contract(self):
        expected_triggers = {
            "nightly.yml": ["  schedule:", "  workflow_dispatch:"],
            "nightly-sign.yml": ["  workflow_dispatch:"],
        }
        for name, expected in expected_triggers.items():
            source = (ROOT / ".github/workflows" / name).read_text()
            events = source.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
            triggers = [line for line in events.splitlines() if line.startswith("  ")
                        and not line.startswith("   ") and line.strip() and not line.lstrip().startswith("#")]
            with self.subTest(workflow=name):
                self.assertEqual(triggers, expected, "workflow triggers must match the reviewed schedule contract")
        producer = (ROOT / ".github/workflows/nightly.yml").read_text()
        crons = re.findall(r"(?m)^    - cron: '([^']+)'$", producer)
        self.assertEqual(crons, ["30 6 * * *"], "scheduled nightly cadence must stay at 06:30 UTC")

    def test_signer_serialization_contract_is_enforced(self):
        assert_nightly_serialization((ROOT / ".github/workflows/nightly-sign.yml").read_text())

    def test_weakened_or_malformed_serialization_is_rejected(self):
        source = (ROOT / ".github/workflows/nightly-sign.yml").read_text()
        for old, new in (
            ("cancel-in-progress: false", "cancel-in-progress: false\n  queue: max"),
            ("cancel-in-progress: false", "cancel-in-progress: true"),
            ("cancel-in-progress: false", "cancel-in-progress: ${{ github.event_name == 'push' }}"),
            ("cancel-in-progress: false\n", ""),
            ("group: vectorcraft-nightly-release", "group: ${{ github.run_id }}"),
            ("group: vectorcraft-nightly-release", "group: release-${{ github.ref }}"),
            ("concurrency:\n", "concurrency: ${{ github.run_id }}\n"),
            ("concurrency:\n", "  concurrency:\n"),
        ):
            with self.subTest(change=new), self.assertRaises(ValueError):
                assert_nightly_serialization(source.replace(old, new))

    def test_no_cache_actions_or_cache_setup_options_in_app_trusted_closure(self):
        for name in ("nightly.yml", "nightly-sign.yml"):
            source = (ROOT / ".github/workflows" / name).read_text()
            executable = "\n".join(line for line in source.splitlines()
                                   if not line.lstrip().startswith("#"))
            with self.subTest(workflow=name):
                self.assertNotRegex(executable, r"(?im)^\s*(?:-\s*)?uses:\s*[^\n]*cache")
                self.assertNotRegex(executable, r"(?im)^\s*[^\s:#]*cache[^\s:#]*:")

    def test_signer_forwards_exactly_the_reviewed_secret_names(self):
        signer = (ROOT / ".github/workflows/nightly-sign.yml").read_text()
        assert_caller_secrets(signer, "release", SIGNER_SECRETS)

    def test_signer_refuses_missing_extra_alias_duplicate_or_inherited_secrets(self):
        signer = (ROOT / ".github/workflows/nightly-sign.yml").read_text()
        header = "    secrets:\n"
        linux = "      LINUX_SIGNING_KEY: ${{ secrets.LINUX_SIGNING_KEY }}\n"
        self.assertIn(linux, signer)
        mutations = {
            "missing name": signer.replace(linux, ""),
            "extra name": signer + "      EXTRA: ${{ secrets.EXTRA }}\n",
            "renamed source": signer.replace(linux, linux.replace("secrets.LINUX_SIGNING_KEY", "secrets.APPLE_ID")),
            "duplicate name": signer.replace(linux, linux + linux),
            "duplicate map": signer + header + linux,
            "quoted duplicate map": signer + '    "secrets": inherit\n',
            "inherit": signer.split(header)[0] + "    secrets: inherit\n",
            "yaml alias": signer.replace(linux, "      LINUX_SIGNING_KEY: *other\n"),
            "yaml merge": signer + "      <<: *other\n",
            "environment": signer + "    environment: release\n",
            "secret outside map": signer.replace("${{ inputs.producer_run_id }}", "${{ secrets.APPLE_ID }}"),
        }
        for change, source in mutations.items():
            with self.subTest(change=change), self.assertRaises(ValueError):
                assert_caller_secrets(source, "release", SIGNER_SECRETS)

    def test_unsigned_caller_has_no_secrets(self):
        producer = (ROOT / ".github/workflows/nightly.yml").read_text()
        assert_caller_secrets(producer, "unsigned", set())
        for suffix in ("    secrets: {}\n", "    secrets: inherit\n",
                       "    secrets:\n      EXTRA: ${{ secrets.EXTRA }}\n",
                       "      extra: ${{ secrets['EXTRA'] }}\n", "      secrets: inherit\n"):
            with self.subTest(suffix=suffix), self.assertRaises(ValueError):
                assert_caller_secrets(producer + suffix, "unsigned", set())

    def test_unsigned_caller_refuses_secret_after_format_brace(self):
        producer = (ROOT / ".github/workflows/nightly.yml").read_text()
        # This inert fixture is never dispatched; the brace is part of the format string.
        env = "env:\n  EXAMPLE: ${{ format('value {0}', secrets.EXAMPLE_ONLY) }}\n\n"
        source = producer.replace("jobs:\n", env + "jobs:\n", 1)
        with self.assertRaisesRegex(ValueError, "secret bindings belong only in the signer map"):
            assert_caller_secrets(source, "unsigned", set())


class NightlyTrustAnchors(unittest.TestCase):
    """The public stable identities each platform's signed nightly must carry (all three platforms)."""

    def setUp(self):
        self.policy = json.loads(INSTALLED_POLICY.read_text())

    def test_each_platform_row_names_its_fixed_artifact_kind_and_stable_identity(self):
        self.assertEqual(set(self.policy["platforms"]), set(NIGHTLY_TRUST))
        for platform, (field, value) in NIGHTLY_TRUST.items():
            row = self.policy["platforms"][platform]
            with self.subTest(platform=platform):
                self.assertEqual(row["unsigned_artifact_name"], f"nightly-unsigned-{platform}",
                                 "the artifact kind is fixed by platform, never a caller pattern")
                self.assertEqual(row["trust"], {field: value}, "trust must be stable's public identity")

    def test_trust_values_have_the_shapes_the_shared_signer_accepts(self):
        rows = self.policy["platforms"]
        self.assertRegex(rows["macos-aarch64"]["trust"]["apple_team_id"], r"^[A-Z0-9]{10}$")
        self.assertRegex(rows["linux-x86_64"]["trust"]["fingerprint"], r"^[0-9A-F]{40}$")
        subject = rows["windows-x86_64"]["trust"]["publisher_subject"]
        self.assertTrue(0 < len(subject) <= 1024 and not set(subject) & {"\r", "\n", "\0"})

    def test_both_callers_use_one_shared_pin_in_uses_and_tooling_revision(self):
        pins = set()
        for name, callee in (("nightly.yml", "nightly-unsigned.yml"), ("nightly-sign.yml", "nightly-release.yml")):
            source = (ROOT / ".github/workflows" / name).read_text()
            uses = re.findall(r"(?m)^    uses: storytold/craft-common-actions/\.github/workflows/"
                              + re.escape(callee) + r"@(\S+)$", source)
            tooling = re.findall(r"(?m)^      tooling-revision: (\S+)$", source)
            with self.subTest(workflow=name):
                self.assertEqual(len(uses), 1)
                self.assertEqual(tooling, uses, "the defining workflow SHA and tooling input must match")
            pins.update(uses)
        self.assertEqual(len(pins), 1, "producer and signer must pin the same shared commit")
        self.assertEqual(pins.pop(), "main", "pin storytold/craft-common-actions to @main")


class NightlyEnabledCallers(unittest.TestCase):
    """Producer and signer run only in their exact context, for the reviewed manual actor."""

    GUARDS = {
        "nightly.yml": "github.repository == 'storytold/vectorcraft' && github.ref == 'refs/heads/main' && "
                       "github.ref_type == 'branch' && (github.event_name == 'schedule' || "
                       "github.event_name == 'workflow_dispatch')",
        "nightly-sign.yml": "github.repository == 'storytold/vectorcraft' && github.event_name == 'workflow_dispatch' && "
                            "github.ref == 'refs/heads/nightly-signer' && github.ref_type == 'branch'",
    }

    def test_enabled_jobs_keep_exact_context_guards(self):
        for name, expected in self.GUARDS.items():
            jobs = (ROOT / ".github/workflows" / name).read_text().split("\njobs:\n", 1)[1]
            guards = job_conditions(jobs)
            with self.subTest(workflow=name):
                self.assertEqual(len(guards), 1)
                indicator, expression = guards[0]
                self.assertEqual(indicator, ">-")
                self.assertEqual(" ".join(expression.split()), expected, "guards may only change with review")

    def test_manual_actors_are_the_release_managers_in_caller_and_policy(self):
        source = (ROOT / ".github/workflows/nightly.yml").read_text()
        policy = json.loads(INSTALLED_POLICY.read_text())
        self.assertEqual(reviewed_manual_actors(source, policy), RELEASE_MANAGERS)
        self.assertEqual(policy["automatic_signer_actors"], ["github-actions[bot]"],
                         "scheduled dispatch signs only as github-actions[bot]")

    def test_an_actor_outside_the_release_managers_is_refused(self):
        source = (ROOT / ".github/workflows/nightly.yml").read_text()
        policy = json.loads(INSTALLED_POLICY.read_text())
        caller = json.dumps(RELEASE_MANAGERS, separators=(",", ":"))
        widened = sorted(RELEASE_MANAGERS + ["echelon-robot"], key=str.lower)
        for change in ("caller", "policy", "both", "order", "case"):
            mutated_source, mutated_policy = source, copy.deepcopy(policy)
            if change in ("caller", "both"):
                mutated_source = source.replace(caller, json.dumps(widened, separators=(",", ":")))
            if change in ("policy", "both"):
                mutated_policy["manual_actors"] = widened
            if change == "order":
                mutated_policy["manual_actors"] = list(reversed(RELEASE_MANAGERS))
            if change == "case":
                mutated_policy["manual_actors"] = [login.lower() for login in RELEASE_MANAGERS]
            with self.subTest(change=change), self.assertRaises(ValueError):
                reviewed_manual_actors(mutated_source, mutated_policy)


def push_block(source):
    """The whole `push:` mapping, blank lines and nested keys included.

    A blank line does not end a YAML mapping, so the block is delimited by indentation rather than
    by contiguous non-empty lines; a path filter after a blank line stays visible to the check.
    """
    lines = source.splitlines()
    for index, line in enumerate(lines):
        if re.fullmatch(r"  push:.*", line):
            block = []
            for follow in lines[index + 1:]:
                if follow.strip() and not follow.startswith("    "):
                    break
                block.append(follow)
            return "\n".join(block)
    return None


class NightlyInstalledPolicy(unittest.TestCase):
    """The installed v3 policy matches the callers, the repository and its documented sources."""

    def setUp(self):
        self.assertFalse(INSTALLED_POLICY.is_symlink())
        self.policy = json.loads(INSTALLED_POLICY.read_text())

    def test_exact_v3_fields_and_repository_identity(self):
        expected = {"schema", "repository", "repository_id", "producer_workflow_id",
                    "producer_workflow_path", "producer_tooling_revision", "producer_workflow_ref",
                    "signer_workflow_path", "signer_tooling_revision", "release_branch", "manual_actors",
                    "automatic_signer_actors", "max_age_seconds", "candidate_policy",
                    "max_artifact_bytes", "platforms"}
        self.assertEqual(set(self.policy), expected)
        self.assertEqual(self.policy["schema"], "craft-nightly-release-policy/v3")
        self.assertEqual(self.policy["repository"], "storytold/vectorcraft")
        self.assertEqual(self.policy["release_branch"], SIGNER_BRANCH,
                         "the signer runs on its dedicated branch")
        self.assertIs(type(self.policy["repository_id"]), int)
        self.assertGreater(self.policy["repository_id"], 0)
        producer_id = self.policy["producer_workflow_id"]
        if producer_id is not None:
            self.assertIs(type(producer_id), int)
            self.assertGreater(producer_id, 0)
            self.assertNotEqual(producer_id,
                                self.policy["candidate_policy"]["required_workflows"][0]["workflow_id"],
                                "the producer is not its own quality workflow")

    def test_paths_and_tooling_match_the_callers(self):
        pin = caller_pin("nightly.yml")
        self.assertEqual(caller_pin("nightly-sign.yml"), pin)
        self.assertEqual(self.policy["producer_workflow_path"], ".github/workflows/nightly.yml")
        self.assertEqual(self.policy["signer_workflow_path"], ".github/workflows/nightly-sign.yml")
        self.assertEqual(self.policy["producer_tooling_revision"], pin)
        self.assertEqual(self.policy["signer_tooling_revision"], pin)
        self.assertEqual(self.policy["producer_workflow_ref"],
                         "storytold/craft-common-actions/.github/workflows/nightly-unsigned.yml@" + pin)

    def test_platforms_equal_the_producer(self):
        built = producer_platforms((ROOT / ".github/workflows/nightly.yml").read_text())
        self.assertEqual(built, list(NIGHTLY_PLATFORMS))
        self.assertEqual(set(self.policy["platforms"]), set(built))

    def test_bounds(self):
        self.assertIs(type(self.policy["max_age_seconds"]), int)
        self.assertTrue(0 < self.policy["max_age_seconds"] <= 604800)
        self.assertIs(type(self.policy["max_artifact_bytes"]), int)
        self.assertTrue(0 < self.policy["max_artifact_bytes"] <= 16 * 1024 ** 3)

    def test_candidate_workflows_run_on_every_main_push(self):
        candidate = self.policy["candidate_policy"]
        self.assertEqual(set(candidate), {"schema", "epoch", "repository", "branch", "required_workflows", "sonar"})
        self.assertEqual(candidate["schema"], "craft-nightly-candidate-policy/v3")
        self.assertEqual((candidate["repository"], candidate["branch"]), ("storytold/vectorcraft", "main"))
        self.assertTrue(isinstance(candidate["epoch"], str) and 0 < len(candidate["epoch"]) <= 128)
        rows = candidate["required_workflows"]
        self.assertTrue(rows)
        for row in rows:
            with self.subTest(workflow=row["workflow_path"]):
                self.assertEqual(set(row), {"workflow_id", "workflow_path", "jobs"})
                self.assertIs(type(row["workflow_id"]), int)
                self.assertNotEqual(row["workflow_path"], self.policy["producer_workflow_path"])
                source = (ROOT / row["workflow_path"]).read_text()
                push = push_block(source)
                self.assertIsNotNone(push, "a required workflow must run on main pushes")
                self.assertIn("branches: [main]", push)
                self.assertNotRegex(push, r"(?m)^\s+paths(?:-ignore)?:", "a path filter would leave candidates without a run")
                names = [job["name"] for job in row["jobs"]]
                self.assertEqual(len(names), len(set(names)))
                for job in row["jobs"]:
                    self.assertEqual(set(job), {"name", "app_id", "applicability"})
                    self.assertEqual((job["app_id"], job["applicability"]), (15368, "required"))

    def test_a_path_filter_after_a_blank_line_is_still_rejected(self):
        workflow = "on:\n  push:\n    branches: [main]\n\n    paths: ['src/**']\n  workflow_dispatch: {}\n"
        block = push_block(workflow)
        self.assertIsNotNone(block)
        self.assertIn("branches: [main]", block)
        self.assertRegex(block, r"(?m)^\s+paths(?:-ignore)?:")
        for ignored in ("paths: ['src/**']", "paths-ignore: ['docs/**']"):
            with self.subTest(ignored=ignored):
                variant = workflow.replace(ignored.split(":")[0] + ": ['src/**']", ignored)
                self.assertRegex(push_block(variant), r"(?m)^\s+paths(?:-ignore)?:",
                                 "a quoted or unquoted filter must not hide behind a blank line")

    def test_sonar_identity_and_reviewed_scope(self):
        sonar = self.policy["candidate_policy"]["sonar"]
        properties = dict(line.split("=", 1) for line in (ROOT / "sonar-project.properties").read_text().splitlines()
                          if line and not line.startswith("#"))
        self.assertEqual(sonar["organization"], properties["sonar.organization"])
        self.assertEqual(sonar["project"], properties["sonar.projectKey"])
        self.assertEqual((sonar["app_id"], sonar["check_name"]), (12526, "SonarCloud Code Analysis"))
        self.assertEqual(sonar["details_url"], "https://sonarcloud.io/dashboard?id=" + sonar["project"] + "&branch=main")
        accepted = {"bugs": "BUG", "vulnerabilities": "VULNERABILITY", "code_smells": "CODE_SMELL",
                    "security_rating": "VULNERABILITY", "new_security_rating": "VULNERABILITY"}
        for cond in sonar["accepted_conditions"]:
            self.assertIn(accepted[cond["metric"]], sonar["issue_types"])
        metrics = [c["metric"] for c in sonar["accepted_conditions"] + sonar["required_conditions"]]
        self.assertEqual(len(metrics), len(set(metrics)))
        keys = [item["key"] for item in sonar["debt"]]
        self.assertEqual(len(keys), len(set(keys)))
        for item in sonar["debt"]:
            with self.subTest(issue=item["key"]):
                self.assertEqual(set(item), {"key", "rule", "component", "type", "severity", "hash"})
                self.assertTrue(item["component"].startswith(sonar["project"] + ":"))
                self.assertIn(item["type"], sonar["issue_types"])
                self.assertRegex(item["hash"], r"^[0-9a-f]{32}$")

    def test_sonar_policy_keeps_the_shared_candidate_contract(self):
        """The Sonar shape craft-common-actions' candidate contract() admits, refused here first.

        An empty issue scope, an accepted condition outside the reviewed issue types, a metric in both
        lists, a missing live gate condition or a widened security bound is refused at admission, so
        this suite must catch it before a nightly run can. `debt` stays empty, so any unresolved
        vulnerability on main is still refused; accepting the new-code rating only records the
        reviewed A threshold instead of demanding a clean rating the live gate does not.
        """
        sonar = self.policy["candidate_policy"]["sonar"]
        accepted = {"bugs": "BUG", "vulnerabilities": "VULNERABILITY", "code_smells": "CODE_SMELL",
                    "security_rating": "VULNERABILITY", "new_security_rating": "VULNERABILITY"}
        gate = {"new_reliability_rating", "new_security_rating", "new_maintainability_rating",
                "new_coverage", "new_duplicated_lines_density", "new_security_hotspots_reviewed"}
        self.assertTrue(sonar["issue_types"], "an empty issue scope is refused as unreviewed")
        self.assertEqual(len(sonar["issue_types"]), len(set(sonar["issue_types"])))
        metrics = {}
        for field in ("accepted_conditions", "required_conditions"):
            for condition in sonar[field]:
                with self.subTest(field=field, metric=condition.get("metric")):
                    expected = {"metric", "comparator", "error_threshold"}
                    if field == "accepted_conditions":
                        expected.add("maximum")
                    self.assertEqual(set(condition), expected)
                    self.assertNotIn(condition["metric"], metrics, "one condition per gate metric")
                    metrics[condition["metric"]] = condition
                    self.assertIn(condition["comparator"], ("GT", "LT"))
                    self.assertRegex(condition["error_threshold"], r"^(?:0|[1-9][0-9]*)(?:\.[0-9]+)?$")
                    if field != "accepted_conditions":
                        continue
                    self.assertIn(condition["metric"], accepted, "an accepted metric outside the reviewed map")
                    self.assertIn(accepted[condition["metric"]], sonar["issue_types"],
                                  "an accepted failure must lie inside the reviewed issue scope")
                    self.assertEqual(condition["comparator"], "GT")
                    self.assertRegex(condition["maximum"], r"^(?:0|[1-9][0-9]*)(?:\.[0-9]+)?$")
                    maximum = Decimal(condition["maximum"])
                    if condition["metric"] in ("security_rating", "new_security_rating"):
                        self.assertIsNone(security_bound_problem(condition["maximum"]),
                                          "the security bound stays the reviewed whole A..E rating")
                        self.assertEqual(condition["error_threshold"], "1", "the reviewed A threshold stays")
                    else:
                        self.assertLessEqual(maximum, len(sonar["debt"]), "accepted failures exceed the reviewed debt")
        self.assertEqual({accepted[c["metric"]] for c in sonar["accepted_conditions"]}, set(sonar["issue_types"]),
                         "accepted conditions and reviewed issue types must cover the same scope")
        self.assertEqual(set(metrics), gate, "every live gate condition stays gated exactly once")

    def test_security_bound_rejects_a_maximum_float_rounds_to_five(self):
        """The shared candidate contract reads the bound as a decimal; float() would hide the widening."""
        self.assertIsNone(security_bound_problem("5"))
        self.assertIsNone(security_bound_problem("5.0"))
        self.assertEqual(security_bound_problem("5.0000000000000001"), "the A..E bound is a whole rating")
        self.assertEqual(security_bound_problem("6"), "the security bound stays A..E")


SIGNER_BRANCH = "nightly-signer"
SHARED = "storytold/craft-common-actions/.github/workflows/"
# App workflows reviewed to call the shared stable release.yml. That callee must carry the
# stable-only environment guard (dry runs and non-release refs bind no environment); the
# nightly-signer settings scan checks the resolved callee before creating or advancing the branch.
REVIEWED_STABLE_RELEASE_CALLERS = {"release.yml"}


def app_workflows():
    return {path.name: path.read_text() for path in sorted((ROOT / ".github/workflows").glob("*.y*ml"))}


PLAIN_KEY_FORBIDDEN_START = frozenset("'\"#{}[],:&*!|>%@`?-")
PLAIN_KEY_STOP = frozenset(":#,{}")


def _scan_double_quoted_key(text):
    idx = 1
    while idx < len(text):
        ch = text[idx]
        if ch == "\\":
            idx += 2
            continue
        if ch == '"':
            return idx + 1
        idx += 1
    return None


def _scan_single_quoted_key(text):
    idx = 1
    while idx < len(text):
        if text[idx] == "'":
            if idx + 1 < len(text) and text[idx + 1] == "'":
                idx += 2
                continue
            return idx + 1
        idx += 1
    return None


def _scan_plain_key(text):
    if text[0] == "-":
        if len(text) < 2 or text[1].isspace() or text[1] in ":#":
            return None
        idx = 2
    elif text[0].isspace() or text[0] in PLAIN_KEY_FORBIDDEN_START:
        return None
    else:
        idx = 1
    while idx < len(text) and text[idx] not in PLAIN_KEY_STOP:
        idx += 1
    return idx


def _match_workflow_key(text):
    """Parse one YAML mapping line into (raw_key, value) in linear time, or None."""
    if not text:
        return None
    if text[0] == '"':
        idx = _scan_double_quoted_key(text)
    elif text[0] == "'":
        idx = _scan_single_quoted_key(text)
    else:
        idx = _scan_plain_key(text)
    if idx is None:
        return None
    if text[0] in "\"'":
        while idx < len(text) and text[idx] in " \t":
            idx += 1
    if idx >= len(text) or text[idx] != ":":
        return None
    raw_key, rest = text[:idx], text[idx + 1:]
    if not rest:
        return raw_key, ""
    if rest[0] not in " \t":
        return None
    return raw_key, rest.lstrip(" \t")


def _workflow_key(text):
    text = text.rstrip()
    if text.startswith('"'):
        return None if "\\" in text else text[1:-1]
    if text.startswith("'"):
        return text[1:-1].replace("''", "'")
    return text


def _workflow_value(text):
    """A one-line scalar value without its comment and quotes; None when escaped or unterminated."""
    text = text.strip()
    if text.startswith('"'):
        quoted = re.match(r'"((?:[^"\\]|\\.)*)"\s*(?:#.*)?$', text)
        return None if quoted is None or "\\" in quoted.group(1) else quoted.group(1)
    if text.startswith("'"):
        quoted = re.match(r"'((?:[^']|'')*)'\s*(?:#.*)?$", text)
        return None if quoted is None else quoted.group(1).replace("''", "'")
    for idx, ch in enumerate(text):
        if ch == "#" and idx > 0 and text[idx - 1].isspace():
            return text[:idx].rstrip()
    return text


def _strip_comment(text):
    """(text without its comment, unterminated) using a quote-aware scan.

    As in YAML, a quote opens a quoted scalar only where a scalar starts (line start or after
    `:`, `-`, `,`, `{` or `[`), and a `#` starts a comment only outside quotes, at the start or
    after whitespace.
    """
    quote, index = None, 0
    while index < len(text):
        char = text[index]
        if quote == '"':
            if char == "\\":
                index += 2
                continue
            if char == '"':
                quote = None
        elif quote == "'":
            if char == "'":
                if text[index + 1:index + 2] == "'":
                    index += 2
                    continue
                quote = None
        elif char in "\"'" and text[:index].rstrip()[-1:] in ("", ":", "-", ",", "{", "["):
            quote = char
        elif char == "#" and (index == 0 or text[index - 1] in " \t"):
            return text[:index].rstrip(), False
        index += 1
    return text.rstrip(), quote is not None


FLOW_QUOTED = re.compile(r"\"(?:[^\"\\]|\\.)*\"|'(?:[^']|'')*'")
FLOW_FORBIDDEN_KEYS = {"environment", "uses"}


def workflow_entries(source):
    """Every mapping entry in a workflow, plus the YAML forms this reader refuses.

    A narrow reader, not a YAML parser (none ships with the runner's Python). Each entry is
    (line, key, value, multiline): plain, single- and double-quoted keys and one-line values in
    block and simple one-line flow mappings. Block scalar bodies are skipped, and an entry whose
    value is a block scalar or continues on the next lines is marked multiline. It refuses whatever
    could hide a key from it: escaped double-quoted keys, explicit `?` keys, merge keys, anchors,
    aliases, tags, tab indentation and nested or multi-line flow.
    """
    lines = source.splitlines()
    entries, refused, block = [], [], None

    def continues(index, indent):
        for follow in lines[index + 1:]:
            stripped = follow.strip()
            if not stripped or stripped.startswith("#"):
                continue
            deeper = len(follow) - len(follow.lstrip(" ")) > indent
            return deeper and not stripped.startswith("- ") and _match_workflow_key(stripped) is None
        return False

    for index, raw in enumerate(lines):
        number = index + 1
        stripped = raw.strip()
        indent = len(raw) - len(raw.lstrip(" "))
        if block is not None:
            if not stripped or indent > block:
                continue
            block = None
        if not stripped or stripped.startswith("#"):
            continue
        if "\t" in raw[:indent + 1]:
            refused.append(f"line {number}: tab indentation"); continue
        body, unterminated = _strip_comment(stripped)
        if unterminated:
            refused.append(f"line {number}: unterminated or multi-line quoted scalar"); continue
        if not body:
            continue
        while body.startswith("- "):
            body = body[2:].lstrip()
        if body == "?" or body.startswith("? "):
            refused.append(f"line {number}: explicit key"); continue
        match = _match_workflow_key(body)
        value = body
        if match is not None:
            key, value = _workflow_key(match[0]), match[1]
            if key is None:
                refused.append(f"line {number}: escaped double-quoted key"); continue
            if key == "<<":
                refused.append(f"line {number}: merge key"); continue
        plain = re.sub(r"\$\{\{.*?\}\}", "", value).strip()
        bare = re.sub(r"\"(?:[^\"\\]|\\.)*\"|'(?:[^']|'')*'", "''", plain)
        if re.match(r"[&*!]", plain):
            refused.append(f"line {number}: anchor, alias or tag")
        is_block = re.fullmatch(r"[|>][0-9+-]*", plain) is not None
        if match is not None:
            entries.append((number, key, _workflow_value(value),
                            is_block or ((value == "" or not is_block) and continues(index, indent))))
        if "{" in bare and bare != "{}":
            masked = re.fullmatch(r"\{([^{}\[\]]*)\}", FLOW_QUOTED.sub("''", value.strip()))
            flow = re.fullmatch(r"\{([^{}\[\]]*)\}", value.strip())
            if any(set(scalar[1:-1]) & set("#{}[],") for scalar in FLOW_QUOTED.findall(value)):
                refused.append(f"line {number}: flow mapping quoted scalar with # or flow punctuation")
            elif masked is None or flow is None:
                refused.append(f"line {number}: nested or multi-line flow mapping")
            else:
                # The masked text only proves the shape: a quoted key ("uses", 'environment') keeps
                # its identity, so the entries are read from the original mapping text, never ''.
                for item in flow.group(1).split(","):
                    entry = _match_workflow_key(item.strip())
                    key = _workflow_key(entry[0]) if entry else None
                    if key is None:
                        refused.append(f"line {number}: unreadable flow mapping entry")
                    elif key in FLOW_FORBIDDEN_KEYS:
                        refused.append(f"line {number}: {key} in a flow mapping (must be block style)")
                    else:
                        entries.append((number, key, _workflow_value(entry[1]), False))
        if match is not None and is_block:
            block = indent
    return entries, refused


def workflow_keys(source):
    """(line, key) for every mapping entry, plus the refused YAML forms."""
    entries, refused = workflow_entries(source)
    return [(number, key) for number, key, _, _ in entries], refused


SHARED_CALLEE = re.compile(r"storytold/craft-common-actions/\.github/workflows/([\w.-]+\.ya?ml)@(\S+)", re.IGNORECASE)
INSPECTED_KEYS = {"environment", "uses"}


def trust_closure_problems(workflows):
    """The nightly-signer trust-closure scan over app workflow sources; empty when the tree is safe.

    Every key it inspects comes from workflow_entries(), never a regex over the raw text.
    """
    problems, stable_callers, signer_calls = [], set(), 0
    for name, source in workflows.items():
        entries, refused = workflow_entries(source)
        problems.extend(name + " uses YAML the scan cannot read (" + reason + ")" for reason in refused)
        for number, key, value, multiline in entries:
            if key not in INSPECTED_KEYS:
                continue
            if key == "environment":
                problems.append(f"{name} binds an environment directly (line {number})")
                continue
            if value is None or multiline:
                problems.append(f"{name} has a uses value the scan cannot read (line {number})")
                continue
            callee = SHARED_CALLEE.fullmatch(value)
            if callee is None:
                if re.search(r"craft-common-actions", value, re.IGNORECASE) and re.search(r"workflows/(nightly-)?release\.ya?ml", value, re.IGNORECASE):
                    problems.append(f"{name} has an unrecognised shared release caller (line {number})")
                continue
            workflow, ref = callee.group(1), callee.group(2)
            if workflow.lower() in ("nightly-release.yml", "nightly-release.yaml"):
                if name == "nightly-sign.yml":
                    signer_calls += 1
                if name != "nightly-sign.yml" or ref != "main":
                    problems.append(name + " calls nightly-release.yml@" + ref)
            if workflow.lower() in ("release.yml", "release.yaml"):
                stable_callers.add(name)
                if ref != "main" and not re.fullmatch(r"[0-9a-f]{40}", ref):
                    problems.append(name + " calls release.yml@" + ref + "; use @main or a reviewed full SHA")
    if stable_callers != REVIEWED_STABLE_RELEASE_CALLERS:
        problems.append("shared release.yml callers are " + ", ".join(sorted(stable_callers)))
    if signer_calls != 1:
        problems.append("nightly-sign.yml must call nightly-release.yml exactly once")
    return problems


class NightlySignerBranchTrustClosure(unittest.TestCase):
    """On refs/heads/nightly-signer, only the pinned signer caller may reach an environment."""

    def test_trust_closure_scan_passes_on_this_tree(self):
        self.assertEqual(trust_closure_problems(app_workflows()), [])

    def test_trust_closure_scan_refuses_each_route_into_an_environment(self):
        tree = app_workflows()
        bad = {
            "a workflow binds an environment": {**tree, "extra.yml": "jobs:\n  x:\n    runs-on: ubuntu-latest\n    environment: release\n"},
            "a double-quoted environment key": {**tree, "extra.yml": 'jobs:\n  x:\n    runs-on: ubuntu-latest\n    "environment": release\n'},
            "a single-quoted environment key": {**tree, "extra.yml": "jobs:\n  x:\n    runs-on: ubuntu-latest\n    'environment' : release\n"},
            "an environment mapping": {**tree, "extra.yml": "jobs:\n  x:\n    runs-on: ubuntu-latest\n    environment:\n      name: release\n"},
            "an environment in a flow mapping": {**tree, "extra.yml": "jobs:\n  x: {runs-on: ubuntu-latest, environment: release}\n"},
            "an escaped key": {**tree, "extra.yml": 'jobs:\n  x:\n    runs-on: ubuntu-latest\n    "environ\\u006dent": release\n'},
            "a merge key": {**tree, "extra.yml": "base: &b\n  runs-on: ubuntu-latest\njobs:\n  x:\n    <<: *b\n"},
            "an explicit key": {**tree, "extra.yml": "jobs:\n  x:\n    ? environment\n    : release\n"},
            "a nested flow mapping": {**tree, "extra.yml": "jobs:\n  x: {steps: [{run: a}]}\n"},
            "a double-quoted uses key copying the signer": {**tree, "extra.yml": 'jobs:\n  x:\n    "uses": ' + SHARED + "nightly-release.yml@" + "a" * 40 + "\n"},
            "a single-quoted uses key": {**tree, "extra.yml": "jobs:\n  x:\n    'uses': " + SHARED + "nightly-release.yml@" + "a" * 40 + "\n"},
            "a quoted uses value": {**tree, "extra.yml": 'jobs:\n  x:\n    uses: "' + SHARED + "nightly-release.yml@" + "a" * 40 + '"\n'},
            "uses in a flow mapping": {**tree, "extra.yml": "jobs:\n  x: {uses: " + SHARED + "nightly-release.yml@" + "a" * 40 + "}\n"},
            "a differently cased owner": {**tree, "extra.yml": "jobs:\n  x:\n    uses: Storytold/Craft-Common-Actions/.github/workflows/nightly-release.yml@" + "a" * 40 + "\n"},
            "a folded uses value": {**tree, "extra.yml": "jobs:\n  x:\n    uses: >-\n      " + SHARED + "nightly-release.yml@" + "a" * 40 + "\n"},
            "a continued uses value": {**tree, "extra.yml": "jobs:\n  x:\n    uses: " + SHARED + "\n      nightly-release.yml@" + "a" * 40 + "\n"},
            "a quoted second signer call": {**tree, "nightly-sign.yml": tree["nightly-sign.yml"] + "  again:\n    \"uses\": " + SHARED + "nightly-release.yml@" + "a" * 40 + "\n"},
            "a hash inside a quoted flow scalar": {**tree, "extra.yml": 'jobs:\n  x: {name: "a} # b", runs-on: ubuntu-latest, environment: release, steps: []}\n'},
            "a single-quoted hash in a flow scalar": {**tree, "extra.yml": "jobs:\n  x: {name: 'a # b', runs-on: ubuntu-latest}\n"},
            "a comma inside a quoted flow scalar": {**tree, "extra.yml": 'jobs:\n  x: {name: "a, environment: release", runs-on: ubuntu-latest}\n'},
            "a bracket inside a quoted flow scalar": {**tree, "extra.yml": 'jobs:\n  x: {name: "[a]", runs-on: ubuntu-latest}\n'},
            "an unterminated quote": {**tree, "extra.yml": 'jobs:\n  x:\n    name: "a\n      b"\n    runs-on: ubuntu-latest\n'},
            "environment in any flow mapping": {**tree, "extra.yml": "jobs:\n  x:\n    runs-on: ubuntu-latest\n    with: {environment: release}\n"},
            "a double-quoted environment key in a flow mapping": {**tree, "extra.yml": 'jobs:\n  x:\n    runs-on: ubuntu-latest\n    with: {"environment": release}\n'},
            "a single-quoted environment key in a flow mapping": {**tree, "extra.yml": "jobs:\n  x:\n    runs-on: ubuntu-latest\n    with: {'environment': release}\n"},
            "a double-quoted uses key in a flow mapping": {**tree, "extra.yml": 'jobs:\n  x: {"uses": ' + SHARED + "nightly-release.yml@" + "a" * 40 + "}\n"},
            "uses in any flow mapping": {**tree, "extra.yml": "jobs:\n  x:\n    steps:\n      - {uses: actions/checkout@v4}\n"},
            "another caller of the signer": {**tree, "extra.yml": "jobs:\n  x:\n    uses: " + SHARED + "nightly-release.yml@" + "a" * 40 + "\n"},
            "a signer caller on a non-main branch or tag ref": {**tree, "nightly-sign.yml": tree["nightly-sign.yml"].replace("nightly-release.yml@main", "nightly-release.yml@v1")},
            "a new stable release caller": {**tree, "extra.yml": "jobs:\n  x:\n    uses: " + SHARED + "release.yml@main\n"},
            "a stable caller on a branch or tag ref": {**tree, "release.yml": tree["release.yml"].replace(SHARED + "release.yml@main", SHARED + "release.yml@v1")},
        }
        for label, workflows in bad.items():
            with self.subTest(case=label):
                self.assertTrue(trust_closure_problems(workflows))

    def test_quoted_keys_in_a_flow_mapping_are_read_not_masked(self):
        entries, refused = workflow_entries('jobs:\n  x: {runs-on: ubuntu-latest, "name": build}\n')
        self.assertEqual(refused, [])
        self.assertIn((2, "name", "build", False), entries, "a quoted key keeps its identity")
        self.assertIn((2, "runs-on", "ubuntu-latest", False), entries)
        _, refused = workflow_entries("jobs:\n  x: {runs-on: ubuntu-latest, 'environment': release}\n")
        self.assertEqual(refused, ["line 2: environment in a flow mapping (must be block style)"])

    def test_signer_dispatch_guard_and_policy_name_the_same_branch(self):
        sign = (ROOT / ".github/workflows/nightly-sign.yml").read_text()
        (_, guard), = job_conditions(sign.split("\njobs:\n", 1)[1])
        self.assertIn("github.ref == 'refs/heads/" + SIGNER_BRANCH + "'", guard)
        self.assertNotIn("refs/heads/release", sign, "the signer no longer runs on the stable branch")
        self.assertEqual(re.findall(r"(?m)^      app-name: (\S+)$", sign), [APP_NAME],
                         "the shared signer needs the reviewed registry app")
        dispatch = (ROOT / ".github/workflows/nightly-dispatch.yml").read_text()
        self.assertEqual(re.findall(r"'ref': '([^']+)'", dispatch), ["refs/heads/" + SIGNER_BRANCH])
        self.assertEqual(json.loads(INSTALLED_POLICY.read_text())["release_branch"], SIGNER_BRANCH)


def dispatch_triggers(source):
    """The dispatch workflow's own triggers, one per line, as a caller may register them."""
    events = source.split("\non:\n", 1)[1].split("\npermissions:", 1)[0]
    return [line for line in events.splitlines() if line.startswith("  ") and not line.startswith("   ")
            and line.strip() and not line.lstrip().startswith("#")]


class NightlyDispatchTransport(unittest.TestCase):
    """The scheduled transport keeps its exact context guard and can only reach the signer branch."""

    EXPECTED_GUARD = "github.repository == 'storytold/vectorcraft' && github.event_name == 'workflow_run'"

    def setUp(self):
        self.source = (ROOT / ".github/workflows/nightly-dispatch.yml").read_text()

    def test_dispatch_job_keeps_exact_context_guard(self):
        jobs = self.source.split("\njobs:\n", 1)[1]
        headers = re.findall(r"(?m)^  (?![\s#])[^\n]+", jobs)
        conditions = job_conditions(jobs)
        self.assertEqual(headers, ["  dispatch:"])
        self.assertEqual(len(conditions), 1, "dispatch job needs its exact context guard")
        indicator, expression = conditions[0]
        self.assertEqual(indicator, ">-")
        self.assertEqual(" ".join(expression.split()), self.EXPECTED_GUARD,
                         "dispatch context guard may only change with review")
        self.assertFalse(literal_off(expression), "scheduled dispatch transport must be enabled")

    def test_only_a_completed_scheduled_producer_is_transported(self):
        self.assertEqual(re.findall(r"(?m)^    workflows: (.+)$", self.source),
                         ["[" + PRODUCER_WORKFLOW_NAME + "]"])
        self.assertEqual(dispatch_triggers(self.source), ["  workflow_run:"],
                         "the transport is not a second entry point")
        self.assertNotIn("schedule:", self.source)
        self.assertIn("producer.get('event') == 'schedule'", self.source)

    def test_the_request_names_the_signer_workflow_and_branch(self):
        self.assertIn("repos/storytold/" + APP_NAME + "/actions/workflows/nightly-sign.yml/dispatches", self.source)
        self.assertNotIn("'ref': 'release'", self.source)


SONAR_SOURCE = "c" * 40


def dispatch_script():
    """The dispatch job's inline Python, as the runner's `shell: python` step receives it."""
    source = (ROOT / ".github/workflows/nightly-dispatch.yml").read_text()
    block = source.split("        run: |\n", 1)[1]
    return textwrap.dedent(block)


class FakeGitHub:
    """Answers the dispatch script's API reads from scripted poll results and records every request."""

    def __init__(self, polls, run=None):
        self.polls = list(polls)
        self.run = run
        self.requests = []
        self.now = 0.0

    def open(self, request, timeout):
        self.requests.append((request.get_method(), request.full_url))
        if request.get_method() == "POST":
            payload = b""
            status = 204
        elif "/check-runs?" in request.full_url:
            done = self.polls.pop(0) if self.polls else False
            rows = [{"head_sha": SONAR_SOURCE, "status": "completed" if done else "in_progress"}]
            payload, status = json.dumps({"check_runs": rows}).encode(), 200
        else:
            runs = [self.run] if self.run else []
            payload, status = json.dumps({"workflow_runs": runs}).encode(), 200
        response = io.BytesIO(payload)
        response.status = status
        return response

    def sleep(self, seconds):
        self.now += seconds


def run_dispatch(github):
    producer = {"head_repository": {"full_name": "storytold/vectorcraft"}, "path": ".github/workflows/nightly.yml",
                "head_branch": "main", "status": "completed", "conclusion": "success", "event": "schedule",
                "id": 7, "run_attempt": 1, "head_sha": SONAR_SOURCE}
    event = {"action": "completed", "repository": {"full_name": "storytold/vectorcraft"}, "workflow_run": producer}
    with tempfile.TemporaryDirectory() as folder:
        path = Path(folder) / "event.json"
        path.write_text(json.dumps(event))
        env = {"GITHUB_REPOSITORY": "storytold/vectorcraft", "GITHUB_EVENT_NAME": "workflow_run",
               "GITHUB_EVENT_PATH": str(path), "GH_TOKEN": "token"}
        clock = SimpleNamespace(monotonic=lambda: github.now, sleep=github.sleep)
        # The script imports `time` while it runs, so it gets this one.
        with mock.patch.dict(os.environ, env), \
                mock.patch("urllib.request.build_opener", return_value=github), \
                mock.patch.dict(sys.modules, time=clock), \
                mock.patch("builtins.print"):
            exec(compile(dispatch_script(), "nightly-dispatch.yml", "exec"), {})


class NightlyDispatchWaitsForSonar(unittest.TestCase):
    """The signer is dispatched only after the producer commit's SonarCloud check completes."""

    def posts(self, github):
        return [url for method, url in github.requests if method == "POST"]

    def test_dispatch_waits_for_the_completed_check_of_the_producer_commit(self):
        github = FakeGitHub([False, False, True])
        run_dispatch(github)
        checks = [url for method, url in github.requests if "/check-runs?" in url]
        self.assertEqual(len(checks), 3)
        self.assertTrue(all("/commits/" + SONAR_SOURCE + "/" in url and "app_id=12526" in url for url in checks))
        self.assertEqual(len(self.posts(github)), 1)
        self.assertEqual(github.requests[-1][0], "POST", "the dispatch comes after the last check read")

    def test_a_sonar_run_that_ended_without_a_check_stops_the_dispatch(self):
        github = FakeGitHub([], run={"id": 9, "status": "completed", "conclusion": "failure"})
        with self.assertRaisesRegex(RuntimeError, "ended without an analysis check"):
            run_dispatch(github)
        self.assertEqual(self.posts(github), [])
        self.assertLessEqual(github.now, 21 * 60, "a finished run does not wait for the whole deadline")

    def test_no_analysis_by_the_deadline_stops_the_dispatch(self):
        github = FakeGitHub([])
        with self.assertRaisesRegex(RuntimeError, "in time"):
            run_dispatch(github)
        self.assertEqual(self.posts(github), [])

    def test_an_analysis_read_after_the_deadline_stops_the_dispatch(self):
        github = FakeGitHub([True])
        answer = github.open

        def slow(request, timeout):
            # The first read starts before the deadline. It ends after the longest time that a hosted job has.
            github.sleep(6 * 60 * 60)
            return answer(request, timeout)

        github.open = slow
        with self.assertRaisesRegex(RuntimeError, "in time"):
            run_dispatch(github)
        self.assertEqual(self.posts(github), [])

    def test_the_job_limit_leaves_room_for_the_whole_wait(self):
        source = (ROOT / ".github/workflows/nightly-dispatch.yml").read_text()
        limits = [int(minutes) for minutes in re.findall(r"(?m)^    timeout-minutes: (\d+)$", source)]
        waits = [int(minutes) for minutes in re.findall(r"deadline = time\.monotonic\(\) \+ (\d+) \* 60", source)]
        self.assertEqual((len(limits), len(waits)), (1, 1))
        self.assertLess(waits[0], limits[0])
        self.assertLessEqual(limits[0], 360, "GitHub ends a hosted job after six hours")


class RerunGitHub(FakeGitHub):
    """A SonarCloud run whose first attempt ended without a check, and what a rerun of it does."""

    STALE_MINUTES = 3
    RERUN_MINUTES = 200

    def __init__(self, conclusion="failure", rerun_posts_check=True, rerun_answer=201,
                 rerun_started=False, **fields):
        super().__init__([])
        self.first = {"id": 9, "status": "completed", "conclusion": conclusion, "run_attempt": 1,
                      "head_sha": SONAR_SOURCE, "event": "workflow_run",
                      "path": ".github/workflows/sonarcloud.yml",
                      "repository": {"full_name": "storytold/vectorcraft"}, **fields}
        self.rerun_posts_check = rerun_posts_check
        self.rerun_answer = rerun_answer
        self.rerun_started = rerun_started or rerun_answer == 201
        self.asked_at = None
        self.newer_run = None
        self.newer_run_minute = None
        self.late_check_minute = None
        self.broken_from = 0
        self.broken_reads = 0

    def rerun_minutes(self):
        """Minutes since GitHub accepted the rerun, or None without one."""
        if self.rerun_started and self.asked_at is not None:
            return (self.now - self.asked_at) / 60
        return None

    def open(self, request, timeout):
        minutes = self.rerun_minutes()
        if request.full_url.endswith("/rerun-failed-jobs"):
            self.requests.append((request.get_method(), request.full_url))
            self.asked_at = self.now
            if isinstance(self.rerun_answer, Exception):
                raise self.rerun_answer
            response = io.BytesIO(b"{}")
            response.status = self.rerun_answer
            return response
        if self.broken_reads and self.now >= self.broken_from:
            self.broken_reads -= 1
            raise http.client.IncompleteRead(b"")
        rerun_ended = minutes is not None and minutes >= self.RERUN_MINUTES
        late_check = self.late_check_minute is not None and self.now >= self.late_check_minute * 60
        self.polls = [late_check or (rerun_ended and self.rerun_posts_check)]
        if minutes is None or minutes < self.STALE_MINUTES:
            self.run = self.first
        elif rerun_ended:
            conclusion = "success" if self.rerun_posts_check else "failure"
            self.run = {**self.first, "run_attempt": 2, "conclusion": conclusion}
        else:
            self.run = {**self.first, "run_attempt": 2, "status": "queued", "conclusion": None}
        if request.full_url.endswith("/actions/runs/9"):
            self.requests.append((request.get_method(), request.full_url))
            response = io.BytesIO(json.dumps(self.run).encode())
            response.status = 200
            return response
        if self.newer_run is not None and (minutes is not None or (
                self.newer_run_minute is not None and self.now >= self.newer_run_minute * 60)):
            self.run = self.newer_run
        return super().open(request, timeout)


class NightlyDispatchRerunsAFailedAnalysis(unittest.TestCase):
    """A failed analysis of the producer's commit gets one rerun, and still has to post its check."""

    RERUN = "https://api.github.com/repos/storytold/vectorcraft/actions/runs/9/rerun-failed-jobs"

    def posts(self, github):
        return [url for method, url in github.requests if method == "POST"]

    def assert_stops(self, github, posts):
        """The wait ends for lack of a check, after exactly these POST requests."""
        with self.assertRaisesRegex(RuntimeError, "ended without an analysis check"):
            run_dispatch(github)
        self.assertEqual(self.posts(github), posts)

    def test_a_failed_canceled_or_timed_out_run_is_rerun_and_then_dispatched(self):
        for conclusion in ("failure", "cancelled", "timed_out"):
            with self.subTest(conclusion):
                github = RerunGitHub(conclusion)
                run_dispatch(github)
                posts = self.posts(github)
                self.assertEqual(posts[:-1], [self.RERUN])
                self.assertTrue(posts[-1].endswith("/nightly-sign.yml/dispatches"))
                self.assertGreaterEqual(github.asked_at, 10 * 60, "a late check gets time to appear first")
                self.assertGreaterEqual(github.rerun_minutes(), RerunGitHub.RERUN_MINUTES)

    def test_a_rerun_that_ends_without_a_check_is_not_rerun_again(self):
        github = RerunGitHub(rerun_posts_check=False)
        self.assert_stops(github, [self.RERUN])
        self.assertGreaterEqual(github.rerun_minutes(), RerunGitHub.RERUN_MINUTES + 20)

    def test_a_newer_canceled_run_does_not_interrupt_an_accepted_rerun(self):
        github = RerunGitHub()
        github.newer_run = {**github.first, "id": 10, "conclusion": "cancelled"}
        run_dispatch(github)
        posts = self.posts(github)
        self.assertEqual(posts[:-1], [self.RERUN])
        self.assertTrue(posts[-1].endswith("/nightly-sign.yml/dispatches"))
        self.assertGreaterEqual(github.rerun_minutes(), RerunGitHub.RERUN_MINUTES)

    def test_the_first_attempts_end_does_not_count_against_an_accepted_rerun(self):
        github = RerunGitHub()
        github.STALE_MINUTES = 15
        run_dispatch(github)
        self.assertEqual(len(self.posts(github)), 2)

    def test_a_rerun_first_seen_ended_gets_its_own_20_minutes(self):
        github = RerunGitHub(rerun_posts_check=False)
        github.STALE_MINUTES = github.RERUN_MINUTES = 15
        self.assert_stops(github, [self.RERUN])
        self.assertGreaterEqual(github.rerun_minutes(), 15 + 20)

    def test_a_different_first_attempt_gets_its_own_10_minutes(self):
        github = RerunGitHub(rerun_answer=202)
        github.newer_run = {**github.first, "id": 10}
        github.newer_run_minute = 5
        self.assert_stops(github, [self.RERUN.replace("/9/", "/10/")])
        self.assertEqual(github.asked_at, (github.newer_run_minute + 10) * 60)
        self.assertEqual(github.now, (github.newer_run_minute + 20) * 60)

    def test_a_started_rerun_is_followed_after_its_answer_is_lost(self):
        for answer in (TimeoutError(), http.client.IncompleteRead(b"")):
            with self.subTest(repr(answer)):
                github = RerunGitHub(rerun_answer=answer, rerun_started=True)
                github.STALE_MINUTES = 15
                github.newer_run = {**github.first, "id": 10, "conclusion": "cancelled"}
                run_dispatch(github)
                posts = self.posts(github)
                self.assertEqual(posts[:-1], [self.RERUN])
                self.assertTrue(posts[-1].endswith("/nightly-sign.yml/dispatches"))
                self.assertGreaterEqual(github.rerun_minutes(), RerunGitHub.RERUN_MINUTES)

    def test_a_lost_answer_without_a_started_rerun_stops_20_minutes_after_the_request(self):
        github = RerunGitHub(rerun_answer=urllib.error.URLError("connection lost"))
        self.assert_stops(github, [self.RERUN])
        self.assertEqual(github.now - github.asked_at, 20 * 60)

    def test_a_refused_rerun_is_asked_for_once_and_stops_after_20_minutes(self):
        refused = urllib.error.HTTPError(self.RERUN, 403, "Forbidden", {}, None)
        self.addCleanup(refused.close)
        for answer in (refused, 202):
            with self.subTest(repr(answer)):
                github = RerunGitHub(rerun_answer=answer)
                self.assert_stops(github, [self.RERUN])
                self.assertLessEqual(github.now, 21 * 60)

    def test_a_check_that_completes_soon_after_the_run_ended_needs_no_rerun(self):
        github = RerunGitHub()
        github.late_check_minute = 5
        run_dispatch(github)
        self.assertEqual([url.rsplit("/", 1)[1] for url in self.posts(github)], ["dispatches"])

    def test_a_read_cut_short_is_polled_again(self):
        github = RerunGitHub()
        github.broken_reads = 2
        run_dispatch(github)
        self.assertEqual(len(self.posts(github)), 2)

    def test_failed_reads_do_not_use_up_the_time_for_the_rerun(self):
        github = RerunGitHub()
        github.broken_from, github.broken_reads = 5 * 60, 30
        run_dispatch(github)
        self.assertEqual(len(self.posts(github)), 2)
        self.assertGreater(github.asked_at, 20 * 60)

    def test_an_outage_does_not_count_as_time_without_a_check(self):
        # The run ends at minute 0, and reads fail from minute 5 to 34. The check completes in the
        # 10 minutes before a rerun, or, for a run that gets none, in the 20 minutes before the stop.
        for fields, check_minute in (({}, 37), ({"run_attempt": 2}, 47)):
            with self.subTest(fields):
                github = RerunGitHub(**fields)
                github.broken_from, github.broken_reads = 5 * 60, 30
                github.late_check_minute = check_minute
                run_dispatch(github)
                self.assertEqual([url.rsplit("/", 1)[1] for url in self.posts(github)], ["dispatches"])
        github = RerunGitHub(run_attempt=2)
        github.broken_from, github.broken_reads = 5 * 60, 30
        self.assert_stops(github, [])
        self.assertEqual(github.now, (30 + 20) * 60)

    def test_only_the_first_failed_attempt_of_the_commits_own_analysis_is_rerun(self):
        others = [{"run_attempt": 2}, {"run_attempt": True}, {"id": 0}, {"id": "9"},
                  {"conclusion": "success"}, {"head_sha": "d" * 40},
                  {"event": "workflow_dispatch"}, {"path": ".github/workflows/ci.yml"},
                  {"repository": {"full_name": "someone/vectorcraft"}}, {"repository": None}]
        for fields in others:
            with self.subTest(fields):
                self.assert_stops(RerunGitHub(**fields), [])


if __name__ == "__main__":
    unittest.main(verbosity=2)
