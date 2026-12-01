"""Convert GeoNames cities15000.txt into res/cities.tsv.

Usage: python -I tools/make_cities.py <cities15000.txt> <out.tsv>
Output columns: name, ascii_name, country, lat (4 dp), lon (4 dp), population;
UTF-8, sorted by population descending. Data (c) GeoNames, CC BY 4.0.
"""
import sys


def main(src, dst):
    rows = []
    with open(src, encoding="utf-8") as f:
        for line in f:
            c = line.rstrip("\n").split("\t")
            if len(c) < 15:
                continue
            name, ascii_name, country = c[1], c[2], c[8]
            lat, lon, pop = float(c[4]), float(c[5]), int(c[14] or 0)
            clean = lambda s: s.replace("\t", " ").strip()
            rows.append((clean(name), clean(ascii_name), country, lat, lon, pop))
    rows.sort(key=lambda r: (-r[5], r[0]))
    with open(dst, "w", encoding="utf-8", newline="\n") as f:
        for n, a, cc, lat, lon, pop in rows:
            f.write(f"{n}\t{a}\t{cc}\t{lat:.4f}\t{lon:.4f}\t{pop}\n")
    print(f"wrote {len(rows)} cities")


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    main(sys.argv[1], sys.argv[2])
