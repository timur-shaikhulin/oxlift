// A table of constants (OxliftIdioms.cpp): applicable when nothing writes
// it (const: Sema; internal and never written: LLVM) and it holds no data
// pointer; a written or external one is not a candidate, a table of
// pointers fails, and so does an external one (other units may write it).
// RUN: %classify --json %t.json %s && FileCheck %s < %t.json
static const unsigned char upper[4] = {'A', 'B', 'C', 'D'};
static int weights[4] = {1, 2, 4, 8};
static int counters[4];
int shared[2] = {1, 2};
static const char *const names[2] = {"zero", "one"};
int use(int i) { counters[i & 3]++; return upper[i & 3] + weights[i & 3] + shared[i & 1] + names[i & 1][0]; }

// CHECK: "const-table": {
// CHECK-NEXT: "candidates": 4,
// CHECK-NEXT: "applicable": 2
// CHECK: "subject": "upper",
// CHECK-NEXT: "rust": "static",
// CHECK-NEXT: "applicable": true,
// CHECK: "by": "sema",
// CHECK-NEXT: "evidence": "declared const: a write would be undefined behaviour in C"
// CHECK: "subject": "weights",
// CHECK-NEXT: "rust": "static",
// CHECK-NEXT: "applicable": true,
// CHECK: "by": "llvm",
// CHECK: "subject": "shared",
// CHECK-NEXT: "rust": "static",
// CHECK-NEXT: "applicable": false,
// CHECK: "evidence": "not written here, but visible to other units, which may"
// CHECK: "subject": "names",
// CHECK-NEXT: "rust": "static",
// CHECK-NEXT: "applicable": false,
// CHECK: "status": "failed",
// CHECK-NEXT: "by": "sema",
// CHECK-NEXT: "evidence": "const char *const"
// CHECK-NOT: "subject": "counters"

// Written but never read: LLVM's passes delete such stores, the C code
// keeps them. Not a table (the write facts come from the IR before any
// pass).
static int flag;
void set_flag(int v) { flag = v; }
// CHECK-NOT: "subject": "flag"
