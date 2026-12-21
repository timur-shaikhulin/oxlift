// Unions, bit-fields and an array of arrays inside a struct: a union's
// member records through their own views, bit-fields by their accessors,
// the array's elements through the member's address.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
struct node {
  int kind;
  union { long i; double d; const char *s; struct { int a, b; } pair; } u;
  unsigned flag : 1;
  unsigned level : 7;
  short tags[2][3];
  struct node *next;
};
static struct node g = {2, {.d = 1.5}, 1, 9, {{1, 2, 3}, {4, 5, 6}}, 0};
int main(void) {
  struct node *n = calloc(2, sizeof *n);
  n->kind = 1; n->u.i = 42; n->flag = 1; n->level = 77; n->tags[1][2] = 9; n->next = &n[1];
  n[1].kind = 3; n[1].u.pair.a = 5; n[1].u.pair.b = 6;
  int pb = n[1].u.pair.b;
  n[1].u.s = "str";
  long *pi = &n->u.i; *pi += 1;
  struct node c = g;
  c.u.d *= 2;
  printf("%d %ld %u %u %d %s %d\n", n->kind, n->u.i, n->flag, n->level, n->tags[1][2], n->next->u.s, pb);
  printf("%d %.2f %u %u %d %d\n", c.kind, c.u.d, c.flag, c.level, c.tags[0][1], g.tags[1][0]);
  n->level++; n->flag = 0;
  printf("%u %u\n", n->level, n->flag);
  free(n);
  return 0;
}
