// The API's pointer facts: with no library rules, what
// the header and the body show: a handle, a handle out-parameter, a scalar
// out-parameter (the place analysis); a buffer's length and a result's
// owner are missing (a rule's), never guessed.
// RUN: rm -rf %t && %oxlift --lib --name facts --api-header %S/Inputs/facts.h --no-build -o %t %s > /dev/null
// RUN: FileCheck %s < %t/api.json
// Level 1 renders the facts: what they settle is typed, a pointer
// missing a fact is a handle of what its C type points to (no
// `Ptr` in public), Level 1 at the crate's root.
// RUN: FileCheck --check-prefix=CAPI %s < %t/src/lib.rs
#include <stdlib.h>
#include <string.h>
#include "Inputs/facts.h"

struct obj { int value; char name[16]; };

int obj_open(const char *zName, obj **ppObj) {
  obj *o = calloc(1, sizeof *o);
  strncpy(o->name, zName, 15);
  *ppObj = o;
  return 0;
}
int obj_get(obj *p, int *pOut) {
  if (pOut)
    *pOut = p->value;
  return 0;
}
const char *obj_name(obj *p) { return p->name; }
int obj_write(obj *p, const void *z, int n) {
  memcpy(&p->value, z, n < 4 ? n : 4);
  return 0;
}
void obj_close(obj *p) { free(p); }

// CHECK: "pointers": 9,
// CHECK: "complete": 6,
// CHECK: "function": "obj_get",
// CHECK: "name": "pOut",
// CHECK: "kind": {
// CHECK-NEXT: "value": "out",
// CHECK-NEXT: "source": "body"
// CHECK: "function": "obj_name",
// CHECK: "param": -1,
// CHECK: "missing": [
// CHECK-NEXT: "owner"
// CHECK: "function": "obj_open",
// CHECK-NEXT: "param": 0,
// CHECK-NEXT: "name": "zName",
// CHECK: "value": "bytes_in",
// CHECK: "missing": [
// CHECK-NEXT: "length"
// CHECK: "function": "obj_open",
// CHECK-NEXT: "param": 1,
// CHECK: "value": "handle_out",

// CAPI: mod capi {
// CAPI: pub fn obj_close(&mut self, p: Handle<obj>) {
// CAPI: pub fn obj_get(&mut self, p: Handle<obj>) -> (i32, i32) {
// CAPI: pub fn obj_name(&mut self, p: Handle<obj>) -> Option<Handle<Text>> {
// CAPI: pub fn obj_open(&mut self, zName: Option<Handle<Text>>) -> (i32, Option<Handle<obj>>) {
// CAPI: pub fn obj_write(&mut self, p: Handle<obj>, z: Option<Handle<Void>>, n: i32) -> i32 {
// CAPI: pub use capi::*;
