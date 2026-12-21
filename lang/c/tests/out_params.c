// Address-taken locals that become Rust locals: a local
// whose address only goes to parameters that read and write through it is
// `let mut x`, passed as `&mut x`; a parameter NULL can reach is an Option.
// Next to them the cases that stay in memory: arithmetic, a stored address,
// a function pointer, a byte view. Each must give the C build's output.
#include <stdio.h>
#include <string.h>

// an out-parameter (SQLite's sqlite3GetInt32)
static int parse_int(const char *z, int *pValue) {
  int v = 0;
  if (*z < '0' || *z > '9')
    return 0;
  while (*z >= '0' && *z <= '9')
    v = v * 10 + (*z++ - '0');
  *pValue = v;
  return 1;
}

// in-out through two levels, the inner one compared with NULL
static void bump_if(long *p, long by) {
  if (p)
    *p += by;
}
static void bump_twice(long *p, long by) {
  bump_if(p, by);
  bump_if(p, by);
}

// NULL passed: an Option all the way
static void maybe_count(int *pn) {
  if (pn != 0)
    (*pn)++;
}

// recursion through the parameter
static void count_down(int n, int *steps) {
  if (n <= 0)
    return;
  *steps = *steps + 1;
  count_down(n - 1, steps);
}

// a pointer to a pointer, and a double
static void first_char(const char *s, const char **out, double *len) {
  *out = s;
  *len = (double)strlen(s) / 2;
}

// stays in memory: arithmetic on the pointer
static void fill2(int *a) {
  a[0] = 1;
  a[1] = 2;
}

// stays in memory: the address is kept
static int *kept;
static void keep(int *p) { kept = p; }

// stays in memory: called through a function pointer
static void set7(int *p) { *p = 7; }

// the value read and the address lent in one call
static int add_to(int *acc, int v) {
  *acc += v;
  return *acc;
}

int main(void) {
  int v = 0;
  int ok = parse_int("1234x", &v);
  printf("parse %d %d\n", ok, v);
  ok = parse_int("x", &v);
  printf("parse %d %d\n", ok, v);

  long total = 10;
  bump_twice(&total, 5);
  bump_if(0, 1);
  printf("bump %ld\n", total);

  int n = 0;
  maybe_count(&n);
  maybe_count(0);
  maybe_count(&n);
  printf("count %d\n", n);

  int steps = 0;
  count_down(5, &steps);
  printf("steps %d\n", steps);

  const char *c = 0;
  double half = 0;
  first_char("hello", &c, &half);
  printf("first %c %.1f\n", *c, half);

  int pair[2];
  fill2(pair);
  printf("pair %d %d\n", pair[0], pair[1]);

  int k = 3;
  keep(&k);
  *kept += 1;
  printf("kept %d\n", k);

  int s = 0;
  void (*setter)(int *) = set7;
  setter(&s);
  printf("set %d\n", s);

  int acc = 5;
  int r = add_to(&acc, acc);
  printf("acc %d %d\n", acc, r);

  unsigned char bytes = 0;
  unsigned u = 0x01020304;
  memcpy(&bytes, &u, 1);
  printf("byte %d\n", bytes);
  return 0;
}
