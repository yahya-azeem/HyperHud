#!/usr/bin/env python3
# AT-SPI2 reader for HyperHud's hybrid computer-use. Walks the accessibility
# tree of the target application and prints on-screen, named elements with their
# screen rectangles and available actions as JSON. Ported in spirit from
# jev-use's Desktop.swift Accessibility walk.
import sys, json

try:
    import gi
    gi.require_version("Atspi", "2.0")
    from gi.repository import Atspi
except Exception as e:  # pragma: no cover
    print(json.dumps({"error": str(e)}))
    sys.exit(0)

MAX_NODES = 500


def extents(node):
    try:
        comp = node.get_component_iface()
        if comp is None:
            return None
        e = comp.get_extents(Atspi.CoordType.SCREEN)
        if e.width <= 0 or e.height <= 0:
            return None
        return (int(e.x), int(e.y), int(e.width), int(e.height))
    except Exception:
        return None


def actions(node):
    try:
        a = node.get_action_iface()
        if a is None:
            return []
        return [a.get_action_name(i) for i in range(a.get_n_actions())]
    except Exception:
        return []


def value_of(node):
    try:
        t = node.get_text_iface()
        if t is not None:
            return t.get_text(0, min(t.get_character_count(), 120))
    except Exception:
        pass
    try:
        v = node.get_value_iface()
        if v is not None:
            return str(v.get_current_value())
    except Exception:
        pass
    return None


def walk(node, out, depth=0):
    if depth > 60 or len(out) >= MAX_NODES:
        return
    try:
        state = node.get_state()
        if state is not None and not state.contains(Atspi.StateType.SHOWING):
            return
    except Exception:
        pass
    role = ""
    try:
        role = node.get_role_name()
    except Exception:
        pass
    name = ""
    try:
        name = (node.get_name() or "").strip()
    except Exception:
        pass
    ext = extents(node)
    if name and ext:
        out.append({
            "role": role,
            "name": name,
            "value": value_of(node),
            "x": ext[0], "y": ext[1], "w": ext[2], "h": ext[3],
            "actions": actions(node),
        })
    try:
        n = node.get_child_count()
    except Exception:
        n = 0
    for i in range(n):
        try:
            child = node.get_child_at_index(i)
        except Exception:
            continue
        if child is not None:
            walk(child, out, depth + 1)
        if len(out) >= MAX_NODES:
            break


def main():
    want = (sys.argv[1] if len(sys.argv) > 1 else "").lower()
    try:
        desktop = Atspi.get_desktop(0)
    except Exception as e:
        print(json.dumps({"error": str(e)}))
        return
    apps = []
    for i in range(desktop.get_child_count()):
        a = desktop.get_child_at_index(i)
        if a is not None:
            apps.append(a)
    target = None
    if want:
        for a in apps:
            try:
                if want in (a.get_name() or "").lower():
                    target = a
                    break
            except Exception:
                pass
    if target is None:
        for a in apps:
            try:
                for j in range(a.get_child_count()):
                    w = a.get_child_at_index(j)
                    st = w.get_state()
                    if st is not None and st.contains(Atspi.StateType.ACTIVE):
                        target = a
                        break
            except Exception:
                pass
            if target is not None:
                break
    if target is None and apps:
        target = apps[-1]
    out = []
    if target is not None:
        for j in range(target.get_child_count()):
            w = target.get_child_at_index(j)
            if w is not None:
                walk(w, out)
    print(json.dumps(out))


main()
