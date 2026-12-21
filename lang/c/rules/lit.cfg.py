# lit tests of oxlift's rules: lang/c/rules/core/test (the core rules); a
# library's (libs/LIB/test: its config and patterns) through libs/lit.cfg.py,
# which loads this. Run: ./oxlift run lit [rules | libs | libs/sqlite]
# Substitutions: %oxlift (./oxlift c), %classify
# (lang/c/classify.py), %cir-rust; FileCheck and not from the LLVM build.
import os
import subprocess

import lit.formats

config.name = "oxlift-rules"
config.test_format = lit.formats.ShTest(execute_external=False)
config.suffixes = [".c", ".test"]
config.excludes = ["Inputs"]
config.test_source_root = os.path.dirname(__file__)
root = os.path.dirname(os.path.dirname(os.path.dirname(config.test_source_root)))
config.test_exec_root = os.path.join(root, "build", "rules-lit")

cir_rust, llvm_build = subprocess.run(
    ["bash", "-c", f'. "{root}/core/env.sh" >/dev/null 2>&1 && printf "%s\\n%s" "$CIR_RUST" "$LLVM_BUILD"'],
    stdout=subprocess.PIPE, text=True, env=os.environ).stdout.split("\n")
# FileCheck and not from the LLVM build (cir-rust may be a snapshot elsewhere:
# OXLIFT_TRANSLATOR: the gates)
llvm_bin = os.path.join(llvm_build, "bin")
config.environment["PATH"] = llvm_bin + os.pathsep + os.environ.get("PATH", "")
for k in ("HOME", "OXLIFT_LLVM_BUILD", "OXLIFT_WORK", "CARGO_HOME", "RUSTUP_HOME", "RUSTC", "OXLIFT_TRANSLATOR", "OXLIFT_RUNTIME"):
    if k in os.environ:
        config.environment[k] = os.environ[k]
config.substitutions.append(("%oxlift", f"{root}/oxlift c"))
config.substitutions.append(("%classify", f"python3 {root}/lang/c/classify.py"))
config.substitutions.append(("%cir-rust", cir_rust))
config.substitutions.append(("%rules", config.test_source_root))
