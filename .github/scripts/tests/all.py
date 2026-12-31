#!/usr/bin/env python3
"""Run the tests of every script in .github/scripts."""
from pathlib import Path
import sys
import unittest

if __name__ == "__main__":
    suite = unittest.defaultTestLoader.discover(str(Path(__file__).resolve().parent), pattern="test_*.py")
    result = unittest.TextTestRunner().run(suite)
    sys.exit(0 if result.testsRun and result.wasSuccessful() else 1)
