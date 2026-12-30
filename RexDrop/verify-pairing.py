"""Check the actual app and extension metadata in an exported RexDrop IPA."""
import argparse
from pathlib import Path
import plistlib
import zipfile


def verify(ipa, config):
    with zipfile.ZipFile(ipa) as archive:
        for target in ("", "PlugIns/Share.appex/"):
            info = plistlib.loads(archive.read(f"Payload/RexDrop.app/{target}Info.plist"))
            host = config["REX_HOST"]
            if (not host or info.get("RexHost") != host or "NSAppTransportSecurity" in info
                    or not info.get("RexGroup", "").endswith(".com.howinator.RexDrop")
                    or "RexPin" in info):
                raise ValueError(f"Invalid pairing in {info['CFBundleIdentifier']}")
            print(info["CFBundleDisplayName"], info["CFBundleShortVersionString"], "pairing verified")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("ipa", type=Path)
    settings = Path(__file__).with_name("Local.xcconfig").read_text()
    verify(parser.parse_args().ipa, dict(line.split(" = ", 1) for line in settings.splitlines()))
