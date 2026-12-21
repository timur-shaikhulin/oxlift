// Pointers, structs, arrays, the heap, function pointers,
// varargs and printf, all over crt::Mem in safe Rust.
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct point { int x, y; const char *name; };
static struct point origin = {0, 0, "origin"};
static const char *words[] = {"alpha", "beta", "gamma"};

static int sum(int n, ...) {
  va_list ap;
  va_start(ap, n);
  int s = 0;
  for (int i = 0; i < n; i++)
    s += va_arg(ap, int);
  va_end(ap);
  return s;
}

static int twice(int x) { return 2 * x; }
static int square(int x) { return x * x; }

static void move(struct point *p, int dx, int dy) {
  p->x += dx;
  p->y += dy;
}

int main(int argc, char **argv) {
  struct point p = origin;
  move(&p, 3, 4);
  int (*ops[2])(int) = {twice, square};
  int *a = malloc(5 * sizeof *a);
  for (int i = 0; i < 5; i++)
    a[i] = ops[i & 1](i);
  char buf[32];
  strcpy(buf, words[1]);
  strcat(buf, "!");
  printf("%s at %d,%d; a=%d %d %d %d %d; sum=%d; %s len %zu; argc=%d\n", p.name, p.x, p.y, a[0], a[1], a[2],
         a[3], a[4], sum(3, 10, 20, 30), buf, strlen(buf), argc > 0);
  printf("%5.2f|%-6s|%x|%e\n", 3.14159, "ab", 255, 12345.678);
  free(a);
  return 0;
}
