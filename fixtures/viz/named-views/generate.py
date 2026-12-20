"""Independent named-view package, five cameras over scene-doc-small. CC-BY-4.0."""
from pathlib import Path
from hashlib import sha256
import json

base = Path(__file__).parent
viz = base.parent


def canonical(v):
    return json.dumps(v, sort_keys=True, separators=(",", ":")).encode("utf8")


cube = json.loads((viz / "viewstate-samples/samples/01-minimal.json").read_bytes())
cube["camera"].update(eye_m=[2.5,2,3.5], up=[0,1,0], near_m=0.1)
cube["camera"]["projection"]["fov_y_rad"] = 0.9272952180016122
cube["viewport"].update(width_px=640, height_px=480)
(viz / "golden-cube/view.json").write_bytes(canonical(cube))
cube["clips"] = [dict(id=1, normal=[0,0,-1], offset_m=0)]
(viz / "golden-cube/clipped.json").write_bytes(canonical(cube))
ids = [line.split()[0] for line in (viz / "scene-doc-small/doc.txt").read_text().splitlines()
       if " characteristic " in line]
views = []
for i in range(5):
    state = json.loads((viz / "viewstate-samples/samples/02-ortho.json").read_bytes())
    state["camera"].update(eye_m=[0.25, 0.125*i if i else 0, 0.5], up=[0,1,0])
    state["viewport"].update(width_px=160, height_px=120)
    state["visibility"] = [dict(entity=ids[i], visible=True)]
    views.append(dict(id=f"01900000-0000-7000-8000-{i+1:012x}", name=f"Detail {i+1}", state=state,
                      digest="sha256:"+sha256(canonical(state)).hexdigest()))
(base / "namedviews.json").write_bytes(canonical(dict(format="fid.namedviews",version=1,views=views)))
