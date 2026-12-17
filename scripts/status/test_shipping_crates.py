#!/usr/bin/env python3
"""Every binary is released from exactly one repository."""

import unittest

from check_registry import shipping_problems


def machine(name: str, crate: str, repository: str | None = None) -> dict:
    row = {"machine_id": name, "crate": crate}
    return row | ({"release_repository": repository} if repository else {})


class ShippingCrateTests(unittest.TestCase):
    def test_binaries_here_and_in_a_family_repository_pass(self) -> None:
        systems = [
            machine("one", "here"),
            machine("two", "moved", "emu198x/family"),
            machine("three", "moved", "emu198x/family"),
        ]
        self.assertEqual(shipping_problems(systems, {"here"}), [])

    def test_each_fault_is_named(self) -> None:
        for systems, shipping, fault in [
            ([], {"stray"}, "crate stray ships but no registry entry names it"),
            ([machine("one", "gone")], set(), "registry names crate gone, which does not ship"),
            (
                [machine("one", "app", "emu198x/family")],
                {"app"},
                "crate app has a release_repository but still ships from here",
            ),
            (
                [machine("one", "app", "emu198x/family"), machine("two", "app")],
                set(),
                "machines that ship in app disagree about release_repository",
            ),
            (
                [machine("one", "app", "someone/else")],
                set(),
                "one: release_repository someone/else is not an emu198x repository",
            ),
        ]:
            with self.subTest(fault=fault):
                self.assertEqual(shipping_problems(systems, shipping), [fault])


if __name__ == "__main__":
    unittest.main()
