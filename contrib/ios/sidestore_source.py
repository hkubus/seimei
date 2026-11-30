"""Generate and validate a SideStore / AltStore source JSON for the iOS app."""
import argparse
from datetime import datetime, timezone
import json
import os
from pathlib import Path
import plistlib
import re
import sys

ROOT = Path(__file__).resolve().parents[2]
DEFAULT_PROJECT_YML = ROOT / "ios" / "project.yml"
DEFAULT_XCCONFIG = ROOT / "ios" / "Config.xcconfig"
DEFAULT_INFO_PLIST = ROOT / "ios" / "Seimei" / "Info.plist"

SOURCE_FILENAME = "sidestore.json"
ICON_FILENAME = "ios-icon.png"
TINT_COLOR = "#8839EF"
APP_SUBTITLE = "Run coding agents from your iPhone."
APP_DESCRIPTION = (
    "Run coding agents from your iPhone. Connects to a meimei server over HTTPS "
    "with Face ID lock, push notifications, and dictation."
)
MAX_VERSIONS = 20

HEX_COLOR_RE = re.compile(r"^#[0-9A-Fa-f]{6}$")
REVERSE_DNS_RE = re.compile(r"^[A-Za-z0-9-]+(\.[A-Za-z0-9-]+)+$")
OS_VERSION_RE = re.compile(r"^[0-9]+(\.[0-9]+){1,2}$")


def parse_xcconfig(path):
    """Parse simple KEY = VALUE assignments from an xcconfig file."""
    values = {}
    for raw_line in Path(path).read_text(encoding="utf-8").splitlines():
        line = raw_line.split("//", 1)[0].strip()
        if not line or line.startswith("#") or "=" not in line:
            continue
        key, val = line.split("=", 1)
        values[key.strip()] = val.strip()
    return values


def parse_project_yml(path):
    """Extract bundle ID variable, versions, and deployment target from ios/project.yml."""
    text = Path(path).read_text(encoding="utf-8")
    result = {}
    patterns = {
        "bundle_id": r'^\s*PRODUCT_BUNDLE_IDENTIFIER:\s*"?([^"\n#]+)"?',
        "version": r'^\s*MARKETING_VERSION:\s*"?([^"\n#]+)"?',
        "build_version": r'^\s*CURRENT_PROJECT_VERSION:\s*"?([^"\n#]+)"?',
        "min_os_version": r'^\s*iOS:\s*"?([^"\n#]+)"?',
    }
    for key, pattern in patterns.items():
        match = re.search(pattern, text, re.MULTILINE)
        if match:
            result[key] = match.group(1).strip()
    return result


def resolve_xcconfig_vars(value, variables):
    """Expand $(VAR) placeholders using xcconfig assignments."""
    def replace(match):
        return variables.get(match.group(1), match.group(0))

    return re.sub(r"\$\(([^)]+)\)", replace, value)


def read_project_metadata(project_yml=DEFAULT_PROJECT_YML, xcconfig=DEFAULT_XCCONFIG, info_plist=DEFAULT_INFO_PLIST):
    """Read default app metadata from ios/project.yml, ios/Config.xcconfig, and Info.plist."""
    project = parse_project_yml(project_yml)
    variables = parse_xcconfig(xcconfig) if Path(xcconfig).exists() else {}
    bundle_id = resolve_xcconfig_vars(project.get("bundle_id", ""), variables)

    app_name = "meimei"
    if Path(info_plist).exists():
        with open(info_plist, "rb") as fh:
            plist = plistlib.load(fh)
        app_name = plist.get("CFBundleDisplayName") or plist.get("CFBundleName") or app_name

    return {
        "name": app_name,
        "bundleIdentifier": bundle_id,
        "version": project.get("version", "1.0"),
        "buildVersion": project.get("build_version", "1"),
        "minOSVersion": project.get("min_os_version", "17.0"),
    }


def read_built_plist(path, fallback=None):
    """Read resolved app metadata from a compiled .app/Info.plist."""
    meta = dict(fallback or {})
    with open(path, "rb") as fh:
        plist = plistlib.load(fh)

    mapping = {
        "name": plist.get("CFBundleDisplayName") or plist.get("CFBundleName"),
        "bundleIdentifier": plist.get("CFBundleIdentifier"),
        "version": plist.get("CFBundleShortVersionString"),
        "buildVersion": plist.get("CFBundleVersion"),
        "minOSVersion": plist.get("MinimumOSVersion"),
    }
    for key, value in mapping.items():
        if isinstance(value, str) and value and "$(" not in value:
            meta[key] = value
    return meta


def sanitize_dns_segment(text):
    """Convert a GitHub owner or repo name into a valid reverse-DNS label."""
    cleaned = re.sub(r"[^A-Za-z0-9-]+", "-", text.lower()).strip("-")
    return cleaned or "app"


def pages_base_url(repo):
    """Return the GitHub Pages base URL for an owner/repo slug."""
    owner, name = repo.split("/", 1)
    return f"https://{owner.lower()}.github.io/{name}"


def source_identifier(repo):
    """Return a reverse-DNS source identifier for an owner/repo slug."""
    owner, name = repo.split("/", 1)
    return f"io.github.{sanitize_dns_segment(owner)}.{sanitize_dns_segment(name)}.source"


def is_valid_iso8601(value):
    """Return True when value is an ISO-8601 date or UTC timestamp."""
    if not isinstance(value, str) or not value:
        return False
    normalized = value[:-1] + "+00:00" if value.endswith("Z") else value
    try:
        datetime.fromisoformat(normalized)
    except ValueError:
        return False
    return True


def is_https_url(value):
    """Return True when value is a non-empty https:// URL."""
    return isinstance(value, str) and value.startswith("https://") and len(value) > len("https://")


def validate_version(entry, index=0):
    """Return a list of schema validation errors for one versions[] entry."""
    errors = []
    prefix = f"versions[{index}]"
    if not isinstance(entry, dict):
        return [f"{prefix} must be an object"]

    for field in ("version", "buildVersion"):
        val = entry.get(field)
        if not isinstance(val, str) or not val.strip():
            errors.append(f"{prefix}.{field} must be a non-empty string")

    if not is_valid_iso8601(entry.get("date")):
        errors.append(f"{prefix}.date must be a valid ISO-8601 date/timestamp")

    download_url = entry.get("downloadURL")
    if not is_https_url(download_url) or not download_url.endswith(".ipa"):
        errors.append(f"{prefix}.downloadURL must be an https:// URL ending in .ipa")

    size = entry.get("size")
    if not isinstance(size, int) or isinstance(size, bool) or size <= 0:
        errors.append(f"{prefix}.size must be a positive integer")

    min_os = entry.get("minOSVersion")
    if not isinstance(min_os, str) or not OS_VERSION_RE.match(min_os):
        errors.append(f"{prefix}.minOSVersion must match major.minor[.patch]")

    if "localizedDescription" in entry and not isinstance(entry["localizedDescription"], str):
        errors.append(f"{prefix}.localizedDescription must be a string")

    return errors


def validate_source(data):
    """Validate a SideStore / AltStore source dictionary and return all error strings."""
    errors = []
    if not isinstance(data, dict):
        return ["source root must be a JSON object"]

    if not isinstance(data.get("name"), str) or not data["name"].strip():
        errors.append("name must be a non-empty string")

    identifier = data.get("identifier")
    if not isinstance(identifier, str) or not REVERSE_DNS_RE.match(identifier):
        errors.append("identifier must be a reverse-DNS string")

    if not is_https_url(data.get("sourceURL")):
        errors.append("sourceURL must be an https:// URL")

    if "iconURL" in data and not is_https_url(data["iconURL"]):
        errors.append("iconURL must be an https:// URL")

    if "tintColor" in data and (not isinstance(data["tintColor"], str) or not HEX_COLOR_RE.match(data["tintColor"])):
        errors.append("tintColor must be a #RRGGBB hex color")

    if "news" in data and not isinstance(data["news"], list):
        errors.append("news must be a list")

    apps = data.get("apps")
    if not isinstance(apps, list) or not apps:
        errors.append("apps must be a non-empty list")
        return errors

    for app_index, app in enumerate(apps):
        prefix = f"apps[{app_index}]"
        if not isinstance(app, dict):
            errors.append(f"{prefix} must be an object")
            continue

        for field in ("name", "developerName", "localizedDescription"):
            val = app.get(field)
            if not isinstance(val, str) or not val.strip():
                errors.append(f"{prefix}.{field} must be a non-empty string")

        bundle_id = app.get("bundleIdentifier")
        if not isinstance(bundle_id, str) or not REVERSE_DNS_RE.match(bundle_id):
            errors.append(f"{prefix}.bundleIdentifier must be a reverse-DNS string")

        if not is_https_url(app.get("iconURL")):
            errors.append(f"{prefix}.iconURL must be an https:// URL")

        tint = app.get("tintColor")
        if not isinstance(tint, str) or not HEX_COLOR_RE.match(tint):
            errors.append(f"{prefix}.tintColor must be a #RRGGBB hex color")

        versions = app.get("versions")
        if not isinstance(versions, list) or not versions:
            errors.append(f"{prefix}.versions must be a non-empty list")
            continue

        seen_pairs = set()
        for ver_index, entry in enumerate(versions):
            ver_errors = validate_version(entry, ver_index)
            errors.extend(f"{prefix}.{err}" for err in ver_errors)
            if isinstance(entry, dict):
                pair = (entry.get("version"), entry.get("buildVersion"))
                if pair in seen_pairs:
                    errors.append(f"{prefix}.versions[{ver_index}] duplicates version/buildVersion {pair}")
                seen_pairs.add(pair)

    return errors


def load_existing_versions(existing_path, bundle_id):
    """Load valid prior versions for bundle_id from an existing source JSON file."""
    if not existing_path or not Path(existing_path).exists():
        return []
    try:
        data = json.loads(Path(existing_path).read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError):
        return []
    if not isinstance(data, dict):
        return []

    for app in data.get("apps", []):
        if isinstance(app, dict) and app.get("bundleIdentifier") == bundle_id:
            return [entry for entry in app.get("versions", []) if not validate_version(entry)]
    return []


def build_source(
    repo,
    bundle_id,
    app_name,
    version,
    build_version,
    min_os_version,
    download_url,
    size,
    date=None,
    version_description="",
    developer_name=None,
    source_name=None,
    existing_versions=None,
):
    """Build a SideStore / AltStore source dictionary with the new version prepended."""
    owner, _ = repo.split("/", 1)
    base_url = pages_base_url(repo)
    icon_url = f"{base_url}/{ICON_FILENAME}"
    source_url = f"{base_url}/{SOURCE_FILENAME}"
    release_date = date or datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")

    new_entry = {
        "version": str(version),
        "buildVersion": str(build_version),
        "date": release_date,
        "localizedDescription": version_description or f"Version {version} (build {build_version}).",
        "downloadURL": download_url,
        "size": int(size),
        "minOSVersion": str(min_os_version),
    }

    merged_versions = [new_entry]
    new_key = (new_entry["version"], new_entry["buildVersion"])
    for prev in existing_versions or []:
        if prev.get("downloadURL") == download_url:
            continue
        if (prev.get("version"), prev.get("buildVersion")) == new_key:
            continue
        merged_versions.append(prev)
        if len(merged_versions) >= MAX_VERSIONS:
            break

    display_name = source_name or app_name
    source = {
        "name": display_name,
        "identifier": source_identifier(repo),
        "sourceURL": source_url,
        "subtitle": APP_SUBTITLE,
        "description": f"SideStore and AltStore source for {display_name}.",
        "iconURL": icon_url,
        "website": f"https://github.com/{repo}",
        "tintColor": TINT_COLOR,
        "apps": [
            {
                "name": app_name,
                "bundleIdentifier": bundle_id,
                "developerName": developer_name or owner,
                "subtitle": APP_SUBTITLE,
                "localizedDescription": APP_DESCRIPTION,
                "iconURL": icon_url,
                "tintColor": TINT_COLOR,
                "versions": merged_versions,
            }
        ],
        "news": [],
    }
    return source


def main(argv=None):
    parser = argparse.ArgumentParser(description="Generate or validate a SideStore / AltStore source JSON.")
    parser.add_argument("--validate", help="Validate an existing source JSON file and exit.")
    parser.add_argument("--repo", help="GitHub repository slug in owner/repo format.")
    parser.add_argument("--ipa", help="Path to the built .ipa file (used for exact byte size).")
    parser.add_argument("--size", type=int, help="Explicit .ipa byte size (overrides --ipa size lookup).")
    parser.add_argument("--info-plist", help="Path to built .app/Info.plist for resolved app metadata.")
    parser.add_argument("--project-yml", default=str(DEFAULT_PROJECT_YML), help="Path to ios/project.yml.")
    parser.add_argument("--xcconfig", default=str(DEFAULT_XCCONFIG), help="Path to ios/Config.xcconfig.")
    parser.add_argument("--download-url", help="Direct HTTPS URL to the GitHub Release .ipa asset.")
    parser.add_argument("--version", help="Override CFBundleShortVersionString.")
    parser.add_argument("--build-version", help="Override CFBundleVersion.")
    parser.add_argument("--min-os-version", help="Override MinimumOSVersion.")
    parser.add_argument("--date", help="ISO-8601 release timestamp (defaults to current UTC time).")
    parser.add_argument("--version-description", default="", help="Release notes for this version entry.")
    parser.add_argument("--existing", help="Optional existing sidestore.json to preserve previous releases.")
    parser.add_argument("--output", help="Output path for the generated JSON (stdout if omitted).")
    args = parser.parse_args(argv)

    if args.validate:
        data = json.loads(Path(args.validate).read_text(encoding="utf-8"))
        errors = validate_source(data)
        if errors:
            for err in errors:
                print(f"error: {err}", file=sys.stderr)
            return 1
        return 0

    if not args.repo or "/" not in args.repo:
        parser.error("--repo must be in owner/repo format")
    if not args.download_url:
        parser.error("--download-url is required")

    size = args.size
    if size is None:
        if not args.ipa:
            parser.error("either --ipa or --size is required")
        size = os.path.getsize(args.ipa)

    meta = read_project_metadata(args.project_yml, args.xcconfig)
    if args.info_plist:
        meta = read_built_plist(args.info_plist, fallback=meta)

    version = args.version or meta["version"]
    build_version = args.build_version or meta["buildVersion"]
    min_os_version = args.min_os_version or meta["minOSVersion"]
    existing_versions = load_existing_versions(args.existing, meta["bundleIdentifier"])

    source = build_source(
        repo=args.repo,
        bundle_id=meta["bundleIdentifier"],
        app_name=meta["name"],
        version=version,
        build_version=build_version,
        min_os_version=min_os_version,
        download_url=args.download_url,
        size=size,
        date=args.date,
        version_description=args.version_description,
        existing_versions=existing_versions,
    )

    errors = validate_source(source)
    if errors:
        for err in errors:
            print(f"error: {err}", file=sys.stderr)
        return 1

    rendered = json.dumps(source, indent=2) + "\n"
    if args.output:
        Path(args.output).write_text(rendered, encoding="utf-8")
    else:
        sys.stdout.write(rendered)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
