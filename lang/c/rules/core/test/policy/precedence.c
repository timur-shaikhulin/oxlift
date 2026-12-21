// The layering (Policy::decide): a per-symbol decision wins over a
// library pattern, which wins over the core rule. use_one.p: the
// decision's role; use_two.p: the pattern's; other.p: the core's (ref).
// RUN: %classify --rules precedence_demo %s | FileCheck %s
int use_one(int *p) { return *p; }
int use_two(int *p) { return *p; }
int other(int *p) { return *p; }

// CHECK: fn use_one {{.*}}(p:ref-mut[project])
// CHECK: fn use_two {{.*}}(p:ref?[project])
// CHECK: fn other {{.*}}(p:ref)
