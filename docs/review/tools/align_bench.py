#!/usr/bin/env python3
"""Align-vs-align benchmark: AuraStitch `align` against PTGui "Align Images".

PTGui 12.27 (standard licence) has no headless alignment, so its side is driven
in the GUI. `align_bench_watch.swift` samples the PTGui process while it runs.

    setup   <bench-dir> <scorecard-dir> <case>...  clone each case's sources
    step    <bench-dir> <cli> <case> <rep>         one alternation step: stash the
            previous PTGui save, time our `align`, open <case> in an empty PTGui
            project. Then click "Align Images", save (default name), close.
            `step <bench-dir> <cli> - 0` stashes the last save.
    analyze <bench-dir> <watch.log> <out.json>     timings, residuals, pose deltas

Sources are APFS-cloned into the bench directory, so PTGui's default "save next
to the first image" never touches an original. `analyze` needs numpy.
"""
import glob
import json
import math
import os
import resource
import shutil
import statistics
import subprocess
import sys
import time


def load(path):
    with open(path) as handle:
        return json.load(handle)


def setup(bench, scorecard, cases):
    out = {}
    for case in cases:
        project = load(f"{scorecard}/{case}/project.aurastitch.json")
        originals = [os.path.normpath(os.path.join(scorecard, case, i["image"]["path"]))
                     for i in project["images"] if i.get("enabled", True)]
        src = f"{bench}/{case}/src"
        os.makedirs(src, exist_ok=True)
        images = [f"{src}/{os.path.basename(p)}" for p in originals]
        assert len(set(images)) == len(originals), case
        for original, clone in zip(originals, images):
            if not os.path.exists(clone):
                subprocess.check_call(["cp", "-c", original, clone])
        out[case] = {"images": images, "originals": originals}
    with open(f"{bench}/cases.json", "w") as handle:
        json.dump(out, handle, indent=1)


def step(bench, cli, case, rep):
    state = f"{bench}/state.json"
    if os.path.exists(state):
        last = load(state)
        saved = glob.glob(f"{bench}/{last['case']}/src/*.pts")
        if saved:
            shutil.move(saved[0], f"{bench}/{last['case']}/ptgui_r{last['rep']}.pts")
            print("saved ptgui", last["case"], last["rep"])
        else:
            print("NO PTGUI SAVE for", last["case"], last["rep"])
        os.remove(state)
    if case == "-":
        return
    images = load(f"{bench}/cases.json")[case]["images"]
    for path in images:  # warm the page cache for both applications
        with open(path, "rb") as handle:
            while handle.read(1 << 22):
                pass
    out = f"{bench}/{case}/ours_r{rep}"
    shutil.rmtree(out, ignore_errors=True)
    os.makedirs(out)
    start = time.time()
    run = subprocess.run([cli, "align", "--level-from-lines", "-i", *images,
                          "-o", f"{out}/aligned.json", "--report", f"{out}/report.json"],
                         capture_output=True, text=True)
    wall = time.time() - start
    usage = resource.getrusage(resource.RUSAGE_CHILDREN)  # align is the only child so far
    with open(f"{out}/align.log", "w") as handle:
        handle.write(run.stdout + run.stderr)
    record = {"case": case, "rep": int(rep), "wall": wall,
              "cpu": usage.ru_utime + usage.ru_stime, "maxrss": usage.ru_maxrss,
              "rc": run.returncode}
    with open(f"{bench}/ours.jsonl", "a") as handle:
        handle.write(json.dumps(record) + "\n")
    print(case, rep, f"ours {wall:.2f}s cpu {record['cpu']:.1f}s rc={run.returncode}")
    opened = time.time()
    subprocess.check_call(["open", "-g", "-a", "/Applications/PTGui.app", *images])
    with open(f"{bench}/opens.jsonl", "a") as handle:
        handle.write(json.dumps({"case": case, "rep": int(rep), "t": opened}) + "\n")
    with open(state, "w") as handle:
        json.dump({"case": case, "rep": rep}, handle)


# --- PTGui timing from the watcher log ----------------------------------------

def read_watch(path):
    cpu, windows = [], []
    with open(path) as handle:
        for line in handle:
            parts = line.split()
            if len(parts) == 3 and parts[0] == "C":
                cpu.append((float(parts[1]), float(parts[2])))
            elif len(parts) >= 2 and parts[0] == "W":
                ids = {}
                for item in (parts[2].split(",") if len(parts) > 2 else []):
                    number, size = item.split(":")
                    ids[number] = tuple(float(v) for v in size.split("x"))
                windows.append((float(parts[1]), ids))
    return cpu, windows


def bursts(samples, cores=0.3, gap=1.0, minimum=0.25):
    """Intervals where the process used more than `cores` CPUs (0.2 s window)."""
    found = []
    for k in range(4, len(samples)):
        t0, c0 = samples[k - 4]
        t1, c1 = samples[k]
        if (c1 - c0) / (t1 - t0) > cores:
            if found and t0 - found[-1][1] < gap:
                found[-1][1] = t1
            else:
                found.append([t0, t1])
    return [(a, b) for a, b in found if b - a > minimum]


def ptgui_times(bench, log):
    cpu, windows = read_watch(log)
    with open(f"{bench}/opens.jsonl") as handle:
        opens = [json.loads(line) for line in handle]
    out = {}
    for n, opened in enumerate(opens):
        t0 = opened["t"]
        t1 = opens[n + 1]["t"] if n + 1 < len(opens) else t0 + 200
        segment = [s for s in cpu if t0 <= s[0] < t1]
        load_burst, align_burst = bursts(segment)[:2]
        start = align_burst[0]
        before = set()
        editor = None
        for t, ids in windows:
            if t < start:
                before = set(ids)
            elif t < t1:
                # The Panorama Editor (about 1255 px wide) opens when Align Images ends.
                if any(w not in before and 1100 < size[0] < 1300 for w, size in ids.items()):
                    editor = t - start
                    break
        out.setdefault(opened["case"], []).append({
            "load": load_burst[1] - load_burst[0],
            "align_to_editor": editor,
            "align_busy": align_burst[1] - start,
        })
    return out


# --- geometry -----------------------------------------------------------------

def ptgui_solution(path):
    import numpy as np
    project = load(path)["project"]
    cams = []
    for group in project["imagegroups"]:
        lens = project["globallenses"][group["globallens"]]
        params = lens["lens"]["params"]
        shift = lens.get("shift", {}).get("params", {})
        w, h = group["size"]
        angles = group["position"]["params"]
        y, p, r = (math.radians(angles[k]) for k in ("yaw", "pitch", "roll"))
        cams.append({
            # Fitted against PTGui's own control points (0.6-3 px); the same
            # order as ptgui_pose_bridge::ptgui_ypr_to_rotation.
            "R": ry(y) @ rx(-p) @ rz(-r),
            "ypr": (angles["yaw"], angles["pitch"], angles["roll"]),
            "f": params["focallength"] * math.hypot(w, h) / params["sensordiagonal"],
            "abc": (params["a"], params["b"], params["c"]),
            "shift": (shift.get("longside", 0.0), shift.get("shortside", 0.0)),
            "size": (w, h),
        })
    points = [(cp["0"][0], np.array(cp["0"][2:4], float), cp["1"][0], np.array(cp["1"][2:4], float))
              for cp in project["controlpoints"] if cp["t"] == 0]
    return cams, points


def our_solution(path, sizes):
    import numpy as np
    project = load(path)
    editor = project["editor"]
    glob_rot = (ry(math.radians(editor.get("global_yaw_deg", 0.0)))
                @ rx(math.radians(editor.get("global_pitch_deg", 0.0)))
                @ rz(math.radians(editor.get("global_roll_deg", 0.0))))
    poses = project["camera_solution"]["poses"]
    cams = []
    for image, size in zip(project["images"], sizes):
        pose = poses[str(image["id"])]
        assert pose.get("lens") is None and pose.get("translation") is None, "pinhole only"
        cams.append({"R": glob_rot @ np.array(pose["rotation"], float), "f": pose["focal_length_px"],
                     "abc": (0.0, 0.0, 0.0), "shift": (0.0, 0.0), "size": size})
    index = {image["id"]: n for n, image in enumerate(project["images"])}
    points = [(index[p["image_i"]], np.array(p["point_i"], float),
               index[p["image_j"]], np.array(p["point_j"], float))
              for p in project["control_points"]["points"] if p.get("enabled", True)]
    return cams, points


def rx(t):
    import numpy as np
    c, s = math.cos(t), math.sin(t)
    return np.array([[1, 0, 0], [0, c, -s], [0, s, c]])


def ry(t):
    import numpy as np
    c, s = math.cos(t), math.sin(t)
    return np.array([[c, 0, s], [0, 1, 0], [-s, 0, c]])


def rz(t):
    import numpy as np
    c, s = math.cos(t), math.sin(t)
    return np.array([[c, -s, 0], [s, c, 0], [0, 0, 1]])


def centre(cam):
    import numpy as np
    w, h = cam["size"]
    long_side, short_side = cam["shift"]
    # Landscape frames; both shift terms are fractions of the long side.
    return np.array([w / 2 + long_side * w, h / 2 + short_side * w])


def radial(cam, radius):
    """panotools polynomial; radius normalised to half the short side."""
    a, b, c = cam["abc"]
    return a * radius ** 3 + b * radius ** 2 + c * radius + (1 - a - b - c)


def residuals(cams, points):
    """Pixel distance in image j of image i's point carried through the solution
    (both directions)."""
    import numpy as np
    out = []
    flip = np.array([1.0, -1.0, 1.0])  # pixel y is down, world y is up
    for i, pi, j, pj in points:
        for a, pa, b, pb in ((i, pi, j, pj), (j, pj, i, pi)):
            src, dst = cams[a], cams[b]
            half = min(src["size"]) / 2
            seen = (pa - centre(src)) / half
            ideal = seen
            for _ in range(8):  # invert the distortion
                ideal = seen / radial(src, np.linalg.norm(ideal))
            ray = np.array([*(ideal * half), src["f"]]) * flip
            cam = (dst["R"].T @ (src["R"] @ ray)) * flip
            if cam[2] <= 0:
                out.append(float("inf"))
                continue
            plane = cam[:2] / cam[2] * dst["f"]
            half = min(dst["size"]) / 2
            plane = plane * radial(dst, np.linalg.norm(plane) / half)
            out.append(float(np.linalg.norm(centre(dst) + plane - pb)))
    return out


def stats(values):
    import numpy as np
    if not values:
        return None
    v = np.array(values)
    return {"mean": float(v.mean()), "median": float(np.median(v)), "p90": float(np.percentile(v, 90))}


def pairs(points):
    count = {}
    for i, _, j, _ in points:
        key = (min(i, j), max(i, j))
        count[key] = count.get(key, 0) + 1
    return {"points": len(points), "pairs": len(count),
            "median_per_pair": statistics.median(count.values()) if count else 0,
            "min_per_pair": min(count.values()) if count else 0}


def compare(ours, theirs):
    """Best single world rotation Q with Q @ ours ~= theirs; what is left over."""
    import numpy as np
    u, _, vt = np.linalg.svd(sum(t["R"] @ o["R"].T for o, t in zip(ours, theirs)))
    q = u @ np.diag([1, 1, np.linalg.det(u @ vt)]) @ vt
    angle = []
    for o, t in zip(ours, theirs):
        trace = np.trace(t["R"].T @ q @ o["R"])
        angle.append(math.degrees(math.acos(max(-1.0, min(1.0, (trace - 1) / 2)))))
    up = q @ np.array([0.0, 1.0, 0.0])
    # PTGui's effective central focal length includes the polynomial's d term.
    focal = [o["f"] / (t["f"] * radial(t, 0.0)) - 1 for o, t in zip(ours, theirs)]
    return {"pose_mean_deg": float(np.mean(angle)), "pose_max_deg": max(angle),
            "focal_delta_pct": 100 * float(np.mean(focal)),
            "level_roll_deg": math.degrees(math.atan2(up[0], up[1])),
            "level_pitch_deg": math.degrees(math.atan2(up[2], up[1]))}


def analyze(bench, log, out_path):
    cases = load(f"{bench}/cases.json")
    with open(f"{bench}/ours.jsonl") as handle:
        ours_runs = [json.loads(line) for line in handle]
    theirs_runs = ptgui_times(bench, log)
    out = {}
    for case in cases:
        runs = [r for r in ours_runs if r["case"] == case]
        report = load(f"{bench}/{case}/ours_r1/report.json")
        row = {
            "images": len(cases[case]["images"]),
            "ours_wall": [r["wall"] for r in runs], "ours_cpu": [r["cpu"] for r in runs],
            "ours_maxrss_mib": max(r["maxrss"] for r in runs) / 2 ** 20,
            "ours_rc": [r["rc"] for r in runs],
            "ours_status": report["status"], "ours_summary": report["summary"],
            "ours_timing": report["timing"],
            "ptgui": theirs_runs[case],
        }
        theirs, their_points = ptgui_solution(f"{bench}/{case}/ptgui_r1.pts")
        row["ptgui_cp"] = pairs(their_points)
        row["ptgui_own"] = stats(residuals(theirs, their_points))
        row["ptgui_focal_px"] = theirs[0]["f"]
        row["ptgui_rep_pose_max_deg"] = max(
            compare(theirs, ptgui_solution(f"{bench}/{case}/ptgui_r{n}.pts")[0])["pose_max_deg"]
            for n in (2, 3))
        solved = load(f"{bench}/{case}/ours_r1/aligned.json")
        if solved.get("camera_solution") and all(r["rc"] == 0 for r in runs):
            ours, our_points = our_solution(f"{bench}/{case}/ours_r1/aligned.json",
                                            [c["size"] for c in theirs])
            row["ours_cp"] = pairs(our_points)
            row["ours_own"] = stats(residuals(ours, our_points))
            row["ours_on_ptgui_cp"] = stats(residuals(ours, their_points))
            row["ptgui_on_our_cp"] = stats(residuals(theirs, our_points))
            row["vs_ptgui"] = compare(ours, theirs)
        out[case] = row
    with open(out_path, "w") as handle:
        json.dump(out, handle, indent=1)
    for case, row in out.items():
        mine = statistics.median(row["ours_wall"])
        align = statistics.median(r["align_to_editor"] for r in row["ptgui"])
        busy = statistics.median(r["align_busy"] for r in row["ptgui"])
        loading = statistics.median(r["load"] for r in row["ptgui"])
        t = row["ours_timing"]
        print(f"{case:12} n={row['images']:2} ours {mine:6.2f} pt {align:5.2f}/{busy:5.2f}+{loading:4.2f} "
              f"det {t['feature_detection_ms'] / 1000:5.1f} match {t['pair_matching_ms'] / 1000:5.1f} "
              f"rss {row['ours_maxrss_mib']:5.0f}")
        for key in ("ours_cp", "ptgui_cp", "ours_own", "ptgui_own", "ours_on_ptgui_cp",
                    "ptgui_on_our_cp", "vs_ptgui"):
            value = row.get(key)
            if value:
                print("     ", key, {k: round(v, 3) for k, v in value.items()})
        print("      ptgui rep-to-rep", round(row["ptgui_rep_pose_max_deg"], 4))


if __name__ == "__main__":
    command, args = sys.argv[1], sys.argv[2:]
    if command == "setup":
        setup(args[0], args[1], args[2:])
    elif command == "step":
        step(*args)
    elif command == "analyze":
        analyze(*args)
    else:
        raise SystemExit(__doc__)
