// Rules with every mistake the C++ compiler cannot catch (errors.test):
// cir-rust --check-rules bad_demo lists them all, FILE:LINE first.
#include "clang/CIR/Oxlift/Library.h"

using namespace clang::oxlift;

OXLIFT_LIBRARY(bad_demo) {
  L.coreVersion = 9;
  L.force(Rule::ApiFunction, {"demo_open"}, "", "");
  L.force(Rule::ApiFresh, {"demo_new"}, "it allocates", "");
  L.disable(Rule::ApiFunction, {"a-b"}, "y");
  L.disable(Rule::ApiVariadic, {"demo_log"}, "z");
  L.disable(Rule::ApiFunction, {"demo_close"}, "one");
  L.disable(Rule::ApiFunction, {"demo_close"}, "two");
  L.pattern(Rule::ApiFunction, true, "utf16", "demo_*16[", "w");
  L.allocators({"demo_malloc"}, "demo_free", {}, "one");
  L.allocators({"demo_pool_get"}, "demo_pool_put", {}, "two");
}
