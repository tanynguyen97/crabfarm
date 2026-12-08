#!/usr/bin/env python3
"""Validate explicit publication recovery before printing dependency-ordered packages."""
import argparse
import json
import urllib.error
import urllib.request

PACKAGES = (
    "crabfarm-protocol", "crabfarm-platform", "crabfarm-compiler",
    "crabfarm-storage", "crabfarm-net", "crabfarm-node",
    "crabfarm-management", "crabfarm",
)


def publication_plan(start_at, exists):
    index = PACKAGES.index(start_at)
    for package in PACKAGES[:index]:
        if not exists(package):
            raise ValueError(f"Cannot resume: the requested version of {package} is not published")
    return list(PACKAGES[index:])


def published(package, version):
    request = urllib.request.Request(
        f"https://crates.io/api/v1/crates/{package}/{version}",
        headers={"User-Agent": "crabfarm-release (github.com/tanynguyen97/crabfarm)"},
    )
    try:
        with urllib.request.urlopen(request, timeout=30) as response:
            value = json.load(response)["version"]
            return value["num"] == version
    except urllib.error.HTTPError as error:
        if error.code == 404:
            return False
        raise


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--version", required=True)
    parser.add_argument("--start-at", choices=PACKAGES, default=PACKAGES[0])
    args = parser.parse_args()
    for package in publication_plan(args.start_at, lambda p: published(p, args.version)):
        print(package)
