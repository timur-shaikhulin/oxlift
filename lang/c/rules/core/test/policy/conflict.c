// Two answers at one level that differ are an error, not "the last one
// wins": the output never depends on the order of the file.
// RUN: not %classify --rules conflict_demo %s 2>&1 | FileCheck %s
int use_one(int *p) { return *p; }

// CHECK: oxlift rules of conflict_demo: patterns[uses] and patterns[ones] differ on ptr.role use_one.p: make one decision (a decision naming the symbol wins over both)
