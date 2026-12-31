import unittest
from opensecond_memory import OpenSecondMemoryClient


class TestPythonSdk(unittest.TestCase):
    def test_client_defaults_and_methods(self) -> None:
        c = OpenSecondMemoryClient(base_url="http://127.0.0.1:8742", token="tok")
        self.assertEqual(c.base_url, "http://127.0.0.1:8742")
        self.assertTrue(callable(c.capabilities))
        self.assertTrue(callable(c.chat_completion))
        self.assertTrue(callable(c.query_table))
        self.assertTrue(callable(c.run_evaluation))


if __name__ == "__main__":
    unittest.main()
