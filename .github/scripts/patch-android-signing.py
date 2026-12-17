#!/usr/bin/env python3
"""Wire release signing into the generated Android Gradle project.

Tauri v2 has no TAURI_ANDROID_* signing env vars (learned 2026-12-16:
run #53 silently produced app-universal-release-unsigned.apk). The
official method (https://tauri.app/distribute/sign/android/) is a
keystore.properties file plus a signingConfigs block in
gen/android/app/build.gradle.kts. gen/android is generated in CI by
`tauri android init` and is not committed, so this patch runs in CI
right after init, before the release build.

keystore.properties (written by the workflow step, never committed)
lives at gen/android/keystore.properties and holds four keys:
storePassword, keyPassword, keyAlias, storeFile. The keystore is
PKCS12, where keytool ignores a distinct -keypass: the key is encrypted
with the store password, so the workflow writes keyPassword equal to
storePassword (run #56 failed with "Given final block not properly
padded" when a distinct key password was supplied).

Every anchor must match exactly once; any miss exits non-zero so a
template change fails CI loudly instead of shipping unsigned again.

Run #55 (2026-12-16) failed compiling the patched script: inside the
android {} receiver scope, `java` resolves to Gradle's
JavaPluginExtension, so `java.util.Properties()` /
`java.io.FileInputStream(...)` are unresolved references. The fix is
top-of-file imports plus unqualified names (as in the official docs).
"""
import re
import sys
from pathlib import Path

SIGNING_BLOCK = """    signingConfigs {
        create("release") {
            val keystorePropertiesFile = rootProject.file("keystore.properties")
            val keystoreProperties = Properties()
            if (keystorePropertiesFile.exists()) {
                keystoreProperties.load(FileInputStream(keystorePropertiesFile))
            }
            keyAlias = keystoreProperties["keyAlias"] as String
            keyPassword = keystoreProperties["keyPassword"] as String
            storeFile = file(keystoreProperties["storeFile"] as String)
            storePassword = keystoreProperties["storePassword"] as String
        }
    }

"""


def fail(msg):
    print(f"patch-android-signing: ERROR: {msg}", file=sys.stderr)
    sys.exit(1)


def main():
    if len(sys.argv) != 2:
        fail("usage: patch-android-signing.py <path-to-build.gradle.kts>")
    path = Path(sys.argv[1])
    text = path.read_text()

    # 0. Imports for Properties/FileInputStream. Inside android {} the
    # name `java` is Gradle's JavaPluginExtension, so fully-qualified
    # java.util/java.io references do not compile (run #55). Normalize
    # any pre-existing qualified uses, then ensure top-of-file imports.
    text = text.replace("java.util.Properties(", "Properties(")
    text = text.replace("java.io.FileInputStream(", "FileInputStream(")
    imports = ""
    if "import java.io.FileInputStream" not in text:
        imports += "import java.io.FileInputStream\n"
    if "import java.util.Properties" not in text:
        imports += "import java.util.Properties\n"
    if imports:
        text = imports + "\n" + text
        print("added Properties/FileInputStream imports")

    # 1. signingConfigs block before buildTypes (skip if already wired).
    if "signingConfigs" in text:
        print("signingConfigs already present, leaving it as is")
        if "keystore.properties" not in text:
            fail("signingConfigs exists but never reads keystore.properties")
    else:
        m = re.search(r"(?m)^[ \t]*buildTypes\s*\{", text)
        if not m:
            fail("buildTypes block not found")
        text = text[: m.start()] + SIGNING_BLOCK + text[m.start() :]
        print("inserted signingConfigs block before buildTypes")

    # 2. signingConfig assignment inside the release build type.
    if 'signingConfig = signingConfigs.getByName("release")' in text:
        print("release signingConfig already assigned")
    else:
        m = re.search(r'(?m)^([ \t]*)getByName\("release"\)\s*\{', text)
        if not m:
            # Some templates use a bare `release {` inside buildTypes.
            bt = re.search(r"(?m)^[ \t]*buildTypes\s*\{", text)
            if bt:
                m = re.search(r"(?m)^([ \t]*)release\s*\{", text[bt.end() :])
                if m:
                    # Rebase match offsets onto the full text.
                    start = bt.end() + m.start()
                    end = bt.end() + m.end()
                    indent = m.group(1) + "    "
                    text = (
                        text[:end]
                        + f'\n{indent}signingConfig = signingConfigs.getByName("release")'
                        + text[end:]
                    )
                    print("assigned release signingConfig (bare release block)")
                    m = None
            if m is None and 'signingConfig = signingConfigs.getByName("release")' not in text:
                fail('release build type not found (no getByName("release") or release block)')
        if m:
            indent = m.group(1) + "    "
            text = (
                text[: m.end()]
                + f'\n{indent}signingConfig = signingConfigs.getByName("release")'
                + text[m.end() :]
            )
            print('assigned release signingConfig (getByName("release") block)')

    path.write_text(text)
    print(f"patched {path}")
    # Show the android block region in the CI log for debuggability.
    start = text.find("signingConfigs")
    if start != -1:
        print("---- signing region ----")
        print(text[max(0, start - 200) : start + 1200])


if __name__ == "__main__":
    main()
