// Records in locals, used through their own pointers: fields through
// their views, = {0} and memset, struct assignment and memcpy.
#include <stdio.h>
#include <string.h>

struct walker {
  int depth;
  long sum;
  const char *name;
  int seen[4];
};

static void visit(struct walker *w, int v) {
  w->depth++;
  w->sum += v;
  w->seen[v & 3]++;
}

static long total(const struct walker *w) { return w->sum + w->depth; }

int main(void) {
  struct walker a = {0};
  struct walker b;
  memset(&b, 0, sizeof b);
  a.name = "a";
  for (int i = 0; i < 10; i++)
    visit(&a, i);
  b = a;
  b.name = "b";
  visit(&b, 7);
  struct walker c;
  memcpy(&c, &b, sizeof c);
  printf("%s %d %ld %d%d%d%d | %s %d %ld | %s %ld\n", a.name, a.depth, a.sum, a.seen[0], a.seen[1], a.seen[2],
         a.seen[3], b.name, b.depth, total(&b), c.name, total(&c));
  return 0;
}
