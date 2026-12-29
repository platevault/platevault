import json, csv, numpy as np
d = json.load(open("sc.json"))
lam = np.array(d["dark"]["lam"]); dark = np.array(d["dark"]["flux"]) * 1e-3
W = {"B": [(440, 94)], "V": [(551, 88)], "R": [(641, 138)], "L": [(550, 300)],
     "Ha7": [(656.28, 7)], "Ha3": [(656.28, 3)], "OIII7": [(500.7, 7)], "Hb7": [(486.1, 7)],
     "HeII7": [(468.6, 7)], "SII7": [(672.4, 7)], "NII7": [(658.4, 7)], "OI7": [(630.0, 7)],
     "NaD7": [(589.3, 7)], "ArIII7": [(713.6, 7)], "duo": [(656.28, 15), (500.7, 35)],
     "tri": [(656.28, 10), (500.7, 24), (486.1, 24)], "lextreme": [(656.28, 7), (500.7, 7)]}

def integ(f, bands):
    edges = sorted((c - w / 2, c + w / 2) for c, w in bands)
    merged = []
    for lo, hi in edges:
        if merged and lo <= merged[-1][1]:
            merged[-1][1] = max(merged[-1][1], hi)
        else:
            merged.append([lo, hi])
    tot = 0.0
    for lo, hi in merged:
        m = (lam >= lo) & (lam <= hi)
        tot += np.sum(f[m]) * 0.1
    return tot

rows = []
for r in csv.DictReader(open("sk.csv")):
    g, c = r["geo"], r["case"]
    moon_sc = np.array(d[g]["flux"]) * 1e-3 - dark
    mi, si = integ(moon_sc, W[c]), integ(dark, W[c])
    ratio_sc = mi / si
    ratio_sk = float(r["ratio"])
    Msc, Msk = 1 + ratio_sc, 1 + ratio_sk
    rows.append(dict(geo=g, case=c, M_sc=Msc, M_sk=Msk, dM=Msk / Msc - 1,
                     moon_mag=-2.5 * np.log10(float(r["moon_int"]) / mi),  # + means skymath Moon fainter
                     sky_mag=-2.5 * np.log10(float(r["sky_int"]) / si)))
json.dump(rows, open("cmp.json", "w"))
print("geo,case,M_skycalc,M_skymath,err_M_pct,moon_mag_err,sky_mag_err")
for x in rows:
    print(f'{x["geo"]},{x["case"]},{x["M_sc"]:.2f},{x["M_sk"]:.2f},{100*x["dM"]:+.0f},{x["moon_mag"]:+.2f},{x["sky_mag"]:+.2f}')
