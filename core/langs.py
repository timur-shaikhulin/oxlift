"""The language modules (docs/oxlift-design.md, "A language module"):
lang/<language>/module.py, each giving NAME (the word of the command),
TRANSLATE (its driver), SUITES (its own suites by name), LIT (its lit
tests' folders), jobs(J, SMOKE, S, END) (its gates), INPUTS (what its
translation reads, for the translation store), PACKAGES and CI_PACKAGES
(its system packages: core/bootstrap.sh, core/ci_setup.sh). Each also has
its env.sh (sourced by core/env.sh: LANG_TRANSLATOR, LANG_RUNTIME,
LANG_TOOLS, LANG_SRC, LANG_BUILD, LANG_RUNTIME_IN_CRATE,
LANG_RUNTIME_FILES) and may have setup.sh and doctor.sh. The shared part
reads them here and names no language."""
import importlib.util
import os

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))


def modules():
    """The language modules (lang/*/module.py: lang/c)."""
    out = []
    d = os.path.join(ROOT, "lang")
    for name in sorted(os.listdir(d)):
        path = os.path.join(d, name, "module.py")
        if os.path.isfile(path):
            spec = importlib.util.spec_from_file_location(f"oxlift_lang_{name}", path)
            m = importlib.util.module_from_spec(spec)
            spec.loader.exec_module(m)
            out.append(m)
    return out


def names():
    return [m.NAME for m in modules()]


def module(name):
    """The language `name`'s module, or None."""
    return next((m for m in modules() if m.NAME == name), None)
