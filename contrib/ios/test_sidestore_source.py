"""Unit tests for SideStore / AltStore source JSON generation and validation."""
import copy
import json
from pathlib import Path
import plistlib
import sys
import tempfile
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))

from sidestore_source import (
    DEFAULT_INFO_PLIST,
    DEFAULT_PROJECT_YML,
    DEFAULT_XCCONFIG,
    ROOT,
    build_source,
    main,
    parse_xcconfig,
    read_built_plist,
    read_project_metadata,
    validate_source,
)


class SideStoreSourceTests(unittest.TestCase):
    def test_reads_repo_ios_metadata_and_icon(self):
        meta = read_project_metadata(DEFAULT_PROJECT_YML, DEFAULT_XCCONFIG, DEFAULT_INFO_PLIST)
        xcconfig = parse_xcconfig(DEFAULT_XCCONFIG)
        self.assertEqual(meta["bundleIdentifier"], xcconfig["SEIMEI_BUNDLE_ID"])
        self.assertEqual(meta["name"], "meimei")
        self.assertEqual(meta["minOSVersion"], "17.0")
        self.assertTrue(meta["version"])
        self.assertTrue(meta["buildVersion"])

        icon = ROOT / "ios" / "Seimei" / "Assets.xcassets" / "AppIcon.appiconset" / "icon.png"
        self.assertTrue(icon.is_file())
        self.assertEqual(icon.read_bytes()[:8], b"\x89PNG\r\n\x1a\n")

    def test_reads_binary_built_info_plist(self):
        with tempfile.TemporaryDirectory() as tmp:
            plist_path = Path(tmp) / "Info.plist"
            payload = {
                "CFBundleDisplayName": "meimei",
                "CFBundleIdentifier": "com.example.seimei",
                "CFBundleShortVersionString": "1.2.3",
                "CFBundleVersion": "420",
                "MinimumOSVersion": "17.0",
            }
            with open(plist_path, "wb") as fh:
                plistlib.dump(payload, fh, fmt=plistlib.FMT_BINARY)

            meta = read_built_plist(plist_path)
            self.assertEqual(meta["name"], "meimei")
            self.assertEqual(meta["bundleIdentifier"], "com.example.seimei")
            self.assertEqual(meta["version"], "1.2.3")
            self.assertEqual(meta["buildVersion"], "420")
            self.assertEqual(meta["minOSVersion"], "17.0")

    def test_cli_generates_valid_source_and_merges_existing_versions(self):
        with tempfile.TemporaryDirectory() as tmp:
            tmp_dir = Path(tmp)
            ipa_path = tmp_dir / "Seimei-unsigned.ipa"
            ipa_bytes = b"PK\x03\x04" + b"x" * 2044
            ipa_path.write_bytes(ipa_bytes)

            plist_path = tmp_dir / "Info.plist"
            with open(plist_path, "wb") as fh:
                plistlib.dump(
                    {
                        "CFBundleDisplayName": "meimei",
                        "CFBundleIdentifier": "com.example.seimei",
                        "CFBundleShortVersionString": "1.0.0",
                        "CFBundleVersion": "100",
                        "MinimumOSVersion": "17.0",
                    },
                    fh,
                    fmt=plistlib.FMT_BINARY,
                )

            out_path = tmp_dir / "sidestore.json"
            tag_url = "https://github.com/example/seimei/releases/download/v1.0.0/Seimei-unsigned.ipa"
            rc = main(
                [
                    "--repo",
                    "example/seimei",
                    "--info-plist",
                    str(plist_path),
                    "--ipa",
                    str(ipa_path),
                    "--download-url",
                    tag_url,
                    "--date",
                    "2026-01-10T12:00:00Z",
                    "--version-description",
                    "Release v1.0.0.",
                    "--output",
                    str(out_path),
                ]
            )
            self.assertEqual(rc, 0)
            self.assertEqual(main(["--validate", str(out_path)]), 0)

            first = json.loads(out_path.read_text(encoding="utf-8"))
            self.assertEqual(first["name"], "meimei")
            self.assertEqual(first["identifier"], "io.github.example.seimei.source")
            self.assertEqual(first["sourceURL"], "https://example.github.io/seimei/sidestore.json")
            self.assertEqual(first["iconURL"], "https://example.github.io/seimei/ios-icon.png")
            self.assertEqual(first["apps"][0]["bundleIdentifier"], "com.example.seimei")
            self.assertEqual(first["apps"][0]["developerName"], "example")
            self.assertEqual(first["apps"][0]["versions"][0]["size"], len(ipa_bytes))
            self.assertEqual(first["apps"][0]["versions"][0]["downloadURL"], tag_url)

            # Publish a rolling ios-latest build: it prepends above v1.0.0.
            latest_url = "https://github.com/example/seimei/releases/download/ios-latest/Seimei-unsigned.ipa"
            rc = main(
                [
                    "--repo",
                    "example/seimei",
                    "--info-plist",
                    str(plist_path),
                    "--ipa",
                    str(ipa_path),
                    "--version",
                    "1.0",
                    "--build-version",
                    "101",
                    "--download-url",
                    latest_url,
                    "--date",
                    "2026-01-11T12:00:00Z",
                    "--existing",
                    str(out_path),
                    "--output",
                    str(out_path),
                ]
            )
            self.assertEqual(rc, 0)
            second = json.loads(out_path.read_text(encoding="utf-8"))
            self.assertEqual(len(second["apps"][0]["versions"]), 2)
            self.assertEqual(second["apps"][0]["versions"][0]["buildVersion"], "101")
            self.assertEqual(second["apps"][0]["versions"][1]["buildVersion"], "100")

            # Re-publishing ios-latest replaces the previous ios-latest entry and keeps v1.0.0.
            ipa_path.write_bytes(b"PK\x03\x04" + b"y" * 3000)
            rc = main(
                [
                    "--repo",
                    "example/seimei",
                    "--info-plist",
                    str(plist_path),
                    "--ipa",
                    str(ipa_path),
                    "--version",
                    "1.0",
                    "--build-version",
                    "102",
                    "--download-url",
                    latest_url,
                    "--date",
                    "2026-01-12T12:00:00Z",
                    "--existing",
                    str(out_path),
                    "--output",
                    str(out_path),
                ]
            )
            self.assertEqual(rc, 0)
            third = json.loads(out_path.read_text(encoding="utf-8"))
            self.assertEqual(len(third["apps"][0]["versions"]), 2)
            self.assertEqual(third["apps"][0]["versions"][0]["buildVersion"], "102")
            self.assertEqual(third["apps"][0]["versions"][0]["size"], 3004)
            self.assertEqual(third["apps"][0]["versions"][1]["downloadURL"], tag_url)

    def test_validate_source_rejects_invalid_fields(self):
        valid = build_source(
            repo="example/seimei",
            bundle_id="com.example.seimei",
            app_name="meimei",
            version="1.0",
            build_version="10",
            min_os_version="17.0",
            download_url="https://github.com/example/seimei/releases/download/ios-latest/Seimei-unsigned.ipa",
            size=4096,
            date="2026-01-12T00:00:00Z",
        )
        self.assertEqual(validate_source(valid), [])

        bad_date = copy.deepcopy(valid)
        bad_date["apps"][0]["versions"][0]["date"] = "not-a-date"
        self.assertTrue(validate_source(bad_date))

        bad_size = copy.deepcopy(valid)
        bad_size["apps"][0]["versions"][0]["size"] = 0
        self.assertTrue(validate_source(bad_size))

        bad_bool_size = copy.deepcopy(valid)
        bad_bool_size["apps"][0]["versions"][0]["size"] = True
        self.assertTrue(validate_source(bad_bool_size))

        bad_url = copy.deepcopy(valid)
        bad_url["apps"][0]["versions"][0]["downloadURL"] = "http://example.com/app.zip"
        self.assertTrue(validate_source(bad_url))

        bad_tint = copy.deepcopy(valid)
        bad_tint["apps"][0]["tintColor"] = "purple"
        self.assertTrue(validate_source(bad_tint))

        dup_versions = copy.deepcopy(valid)
        dup_versions["apps"][0]["versions"].append(copy.deepcopy(valid["apps"][0]["versions"][0]))
        self.assertTrue(validate_source(dup_versions))


if __name__ == "__main__":
    unittest.main()
