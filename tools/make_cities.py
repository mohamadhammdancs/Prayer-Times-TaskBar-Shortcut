"""Convert GeoNames cities15000.txt (+ alternateNamesV2) into res/cities.tsv.

Usage: python -I tools/make_cities.py <cities15000.txt> <alternateNamesV2.zip|.txt> <out.tsv>
Output columns: name, ascii_name, country, lat (4 dp), lon (4 dp), population, ar;
UTF-8, sorted by population descending. `ar` is the city's Arabic name (isolanguage "ar":
a preferred name first, else the shortest; colloquial and historic names are skipped), or
empty when GeoNames has none. Data (c) GeoNames, CC BY 4.0.
"""
import io
import sys
import zipfile


def clean(s):
    return s.replace("\t", " ").replace("\r", " ").replace("\n", " ").strip()


def open_alternates(path):
    """A text stream over alternateNamesV2.txt, read straight from the zip when given one."""
    if path.lower().endswith(".zip"):
        z = zipfile.ZipFile(path)
        return io.TextIOWrapper(z.open("alternateNamesV2.txt"), encoding="utf-8")
    return open(path, encoding="utf-8")


def arabic_names(path, wanted):
    """{geonameid: arabic name} for the ids in `wanted`."""
    best = {}  # id -> (not preferred, length, name)
    with open_alternates(path) as f:
        for line in f:
            c = line.rstrip("\n").split("\t")
            if len(c) < 4 or c[2] != "ar" or c[1] not in wanted:
                continue
            flag = lambda i: len(c) > i and c[i] == "1"
            if flag(6) or flag(7):  # colloquial, historic
                continue
            name = clean(c[3])
            if not name:
                continue
            key = (not flag(4), len(name), name)
            if c[1] not in best or key < best[c[1]]:
                best[c[1]] = key
    return {gid: k[2] for gid, k in best.items()}


def main(src, alternates, dst):
    rows = []
    with open(src, encoding="utf-8") as f:
        for line in f:
            c = line.rstrip("\n").split("\t")
            if len(c) < 15:
                continue
            gid, name, ascii_name, country = c[0], c[1], c[2], c[8]
            lat, lon, pop = float(c[4]), float(c[5]), int(c[14] or 0)
            rows.append((gid, clean(name), clean(ascii_name), country, lat, lon, pop))
    ar = arabic_names(alternates, {r[0] for r in rows})
    rows.sort(key=lambda r: (-r[6], r[1]))
    with open(dst, "w", encoding="utf-8", newline="\n") as f:
        for gid, n, a, cc, lat, lon, pop in rows:
            f.write(f"{n}\t{a}\t{cc}\t{lat:.4f}\t{lon:.4f}\t{pop}\t{ar.get(gid, '')}\n")
    print(f"wrote {len(rows)} cities, {sum(1 for r in rows if r[0] in ar)} with an Arabic name")


if __name__ == "__main__":
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2], sys.argv[3])
