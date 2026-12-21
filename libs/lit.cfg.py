# lit tests of the libraries' rules (libs/LIB/test): the C module's lit
# configuration (lang/c/rules/lit.cfg.py: its substitutions), over libs/.
import os

here = os.path.dirname(os.path.abspath(__file__))
lit_config.load_config(config, os.path.join(os.path.dirname(here), "lang", "c", "rules", "lit.cfg.py"))
config.name = "oxlift-libs"
config.test_source_root = here
config.test_exec_root = os.path.join(os.path.dirname(here), "build", "libs-lit")
# (only a library's test/ holds lit tests: its C sources, suites and
# crate tests are not)
config.excludes = ["Inputs", "src", "tests", "suites", "templates", "compare", "survey"]
