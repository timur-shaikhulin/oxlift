// The rules of the test libraries of precedence.c and conflict.c.
#include "clang/CIR/Oxlift/Library.h"

using namespace clang::oxlift;

// A pattern (the library level) and a decision naming one of its symbols,
// which wins.
OXLIFT_LIBRARY(precedence_demo) {
  L.version = "1";
  L.coreVersion = 1;
  L.pattern(Rule::PtrRole, false, "uses", "use_*.p", "every use_* takes an optional pointer").value = "ref?";
  L.force(Rule::PtrRole, {"use_one.p"}, "use_one writes through it", "demo.c use_one").value = "ref-mut";
}

// Two patterns matching one symbol with different answers: an error.
OXLIFT_LIBRARY(conflict_demo) {
  L.version = "1";
  L.coreVersion = 1;
  L.pattern(Rule::PtrRole, false, "uses", "use_*.p", "every use_* takes an optional pointer").value = "ref?";
  L.pattern(Rule::PtrRole, false, "ones", "*_one.p", "every *_one writes").value = "ref-mut";
}

// The project level for lang/c/tests/profile.c (oxlift classify --check): an
// allocator pool with no body here, and a role only the project knows.
OXLIFT_LIBRARY(profile_test) {
  L.version = "1";
  L.coreVersion = 1;
  L.allocators({"pool_get"}, "pool_put", {}, "the pool is defined elsewhere; no generic rule can see into it")
      .opaque = true;
  L.force(Rule::PtrRole, {"Stmt.db"}, "a statement points back to its connection, which outlives it",
          "the library's design (Conn owns its statements)")
      .value = "context";
}
