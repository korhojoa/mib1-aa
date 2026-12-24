#!/bin/bash
# SPDX-License-Identifier: GPL-3.0-only
set -euo pipefail

cd "$(dirname "$0")/../.."
work=$(mktemp -d)
trap 'rm -r "$work"' EXIT
jdk=${JAVA_HOME:?Set JAVA_HOME to a JDK 8 installation}/bin
mkdir "$work/api" "$work/stamps" "$work/classes" "$work/tests"
javac=("$jdk/javac" -encoding US-ASCII -source 1.2 -target 1.2 -Xlint:-options -sourcepath '')

mapfile -d '' -t signatures < <(find tests/mhig-ci/signatures -name '*.java' -print0)
"${javac[@]}" -d "$work/api" "${signatures[@]}"

for feature in core touch; do
    source_dir="units/mhig/src/$feature"
    mapfile -d '' -t sources < <(find "$source_dir" -name '*.java' -print0)
    if [[ -f "$source_dir/SHARED-SOURCES" ]]; then
        while IFS= read -r source; do
            sources+=("src/$source")
        done < <(sed '/^[[:space:]]*#/d; /^[[:space:]]*$/d' "$source_dir/SHARED-SOURCES")
    fi
    package=org.korho.lsdextender
    if [[ "$feature" != core ]]; then
        package+=".$feature"
    fi
    mkdir "$work/stamps/$feature"
    cat > "$work/stamps/$feature/Build.java" <<STAMP
package $package;

public final class Build {
    public static final String BANNER = "lsd-extender-$feature CI";
    public static final String UNIT = "mhig";
    private Build() {}
}
STAMP
    "${javac[@]}" -cp "$work/api:$work/classes" -d "$work/classes" \
        "${sources[@]}" "$work/stamps/$feature/Build.java"
done

"$jdk/jar" cf "$work/lsd-extender.jar" -C "$work/classes" .
"$jdk/jar" tf "$work/lsd-extender.jar" | awk '
    /[.]class$/ {
        ++classes
        if ($0 !~ /^org[/]korho[/]/) {
            print "Unexpected class in MHIG archive: " $0 > "/dev/stderr"
            failed = 1
        }
    }
    END {
        print classes + 0, "project classes in the MHIG archive"
        exit (failed || !classes)
    }
'
classpath="$work/api:$work/lsd-extender.jar:$work/tests"
"$jdk/javac" -encoding US-ASCII -Xlint:all -Werror -cp "$classpath" -d "$work/tests" \
    tests/mhig-entry/AndroidAutoEntryTest.java tests/mhig-entry/AndroidAutoStartupTest.java
"$jdk/java" -Xverify:all -cp "$classpath" org.korho.lsdextender.touch.AndroidAutoEntryTest
"$jdk/java" -Xverify:all -cp "$classpath" org.korho.lsdextender.touch.AndroidAutoStartupTest \
    "$PWD/units/mhig/assets/android-auto.png"
