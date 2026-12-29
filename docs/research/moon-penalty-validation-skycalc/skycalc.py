import sys, json, os
from skycalc_cli.skycalc import SkyModel
import numpy as np

out = {}
cases = [("dark", "N", 180, 30)]
for sep in (10, 30, 60, 85):
    cases.append((f"full_{sep}", "Y", 180, sep))
for sun in (90, 135):  # phase: moon_sun_sep 90 = quarter, 135 = ~85% illum? (sep angle)
    for sep in (30, 85):
        cases.append((f"sun{sun}_{sep}", "Y", sun, sep))
for name, moon, sun, sep in cases:
    p = dict(airmass=1.414, pwv_mode="pwv", pwv=2.5, season=0, time=0,
             incl_moon=moon, moon_sun_sep=sun, moon_target_sep=sep, moon_alt=45.0,
             moon_earth_dist=1.0, incl_starlight="N", incl_zodiacal="Y", ecl_lon=135.0,
             ecl_lat=90.0, incl_loweratm="Y", incl_upperatm="Y", incl_airglow="Y",
             incl_therm="N", wmin=380.0, wmax=1000.0, wgrid_mode="fixed_wavelength_step",
             wdelta=0.1, wres=20000, lsf_type="none", lsf_gauss_fwhm=5.0, lsf_boxcar_fwhm=5.0,
             observatory="paranal")
    m = SkyModel()
    m.callwith(p)
    import io; from astropy.io import fits; d = fits.open(io.BytesIO(m.data))[1].data
    out[name] = {"lam": d["lam"].tolist(), "flux": d["flux"].tolist()} if name == "dark" else {"flux": d["flux"].tolist()}
    print(name, file=sys.stderr)
json.dump(out, open("sc.json", "w"))
