import unittest
from publish_plan import PACKAGES, publication_plan


class PublicationTests(unittest.TestCase):
    def test_normal_publish_does_not_query_or_skip_packages(self):
        def unexpected(_):
            self.fail('Normal publication must not query crates.io')
        self.assertEqual(publication_plan(PACKAGES[0], unexpected), list(PACKAGES))

    def test_resume_checks_each_skipped_version_and_preserves_order(self):
        checked = []
        def exists(package):
            checked.append(package)
            return True
        self.assertEqual(publication_plan('crabfarm-net', exists), list(PACKAGES[4:]))
        self.assertEqual(checked, list(PACKAGES[:4]))

    def test_resume_refuses_to_skip_unpublished_dependencies(self):
        with self.assertRaises(ValueError):
            publication_plan('crabfarm', lambda _: False)

    def test_unknown_start_is_refused(self):
        with self.assertRaises(ValueError):
            publication_plan('unknown', lambda _: True)


if __name__ == '__main__':
    unittest.main()
