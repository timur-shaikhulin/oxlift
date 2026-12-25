// A small struct copied through a local to two places: clang makes a vector
// of its equal fields (issue 54). The C has none.
#include <stdio.h>
#include <stddef.h>

struct mark { size_t index, line, column; };
struct event { int type; struct mark start, end; };

__attribute__((noinline)) static void set(struct event *e, const struct mark *m) {
    struct mark a = *m;
    a.column++;
    e->start = a;
    e->end = a;
}
__attribute__((noinline)) static void whole(struct event *e, const struct mark *m) {
    struct mark a = *m;
    e->start = a;
    e->end = a;
}
// one of two, on two ways into a block
__attribute__((noinline)) static void choose(struct event *e, const struct mark *m, const struct mark *n, int c) {
    struct mark a;
    if (c)
        a = *m;
    else {
        a = *n;
        a.line += 10;
    }
    e->start = a;
    e->end = a;
}
struct four { int a, b, c, d; };
__attribute__((noinline)) static void ints(struct four *p, struct four *q, const struct four *from, int n) {
    struct four x = *from;
    for (int k = 0; k < n; k++) {
        *p++ = x;
        *q++ = x;
    }
}
struct reals { double x, y; };
__attribute__((noinline)) static void reals(struct reals *p, const struct reals *from, int c) {
    struct reals r = *from;
    if (c)
        r = p[1];
    p[0] = r;
    p[2] = r;
}

int main(void) {
    struct mark m = {1, 2, 3}, n = {4, 5, 6};
    struct event e;
#define SHOW printf("%zu %zu %zu, %zu %zu %zu\n", e.start.index, e.start.line, e.start.column, e.end.index, e.end.line, e.end.column)
    set(&e, &m); SHOW;
    whole(&e, &n); SHOW;
    choose(&e, &m, &n, 1); SHOW;
    choose(&e, &m, &n, 0); SHOW;
    struct four f = {1, -2, 3, -4}, p[2], q[2];
    ints(p, q, &f, 2);
    printf("%d %d %d %d %d\n", p[1].a, p[1].b, q[0].c, q[1].d, p[0].d);
    struct reals r[3] = {{0, 0}, {1.5, -2.5}, {0, 0}}, s = {3.25, 4};
    reals(r, &s, 0);
    printf("%g %g %g %g\n", r[0].x, r[0].y, r[2].x, r[2].y);
    reals(r, &s, 1);
    printf("%g %g %g %g\n", r[0].x, r[0].y, r[2].x, r[2].y);
    return 0;
}
