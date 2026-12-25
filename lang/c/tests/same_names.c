// Structs of one name, each with its own fields' places: C keeps a struct's
// name to its file or block (issue 56).
#include <stdio.h>
#include <string.h>

struct item { int first, second; };

__attribute__((noinline)) static int plain(const struct item *p) { return p->second; }
__attribute__((noinline)) static void set(struct item *p, int v) { p->second = v; }

__attribute__((noinline)) static int wide(const void *a) {
    struct item { int first, other, second; };
    const struct item *p = a;
    return p->second * 10 + p->other;
}
__attribute__((noinline)) static void set_wide(void *a, int v) {
    struct item { int first, other, second; };
    struct item *p = a;
    p->second = v;
    p->other = v + 1;
}
// the same places, other names; and a longer field before
__attribute__((noinline)) static int renamed(const void *a) {
    struct item { int left, right; };
    const struct item *p = a;
    return p->right - p->left;
}
__attribute__((noinline)) static long longer(const void *a) {
    struct item { long first; int second; };
    const struct item *p = a;
    return p->first + p->second;
}
__attribute__((noinline)) static void touch(void *p) { memset((char *)p + 8, 1, 2); }
// one that stays in memory
__attribute__((noinline)) static int local(int n) {
    struct item { char tag; int second, first; } x;
    memset(&x, n, sizeof x);
    x.second = n;
    touch(&x);
    return x.first * 1000 + x.second + x.tag;
}

// a nested field's joined name is another field's
struct joined { struct { int b; } a; int a_b; int a_b_2; };
__attribute__((noinline)) static int inner(const struct joined *p) { return p->a.b; }
__attribute__((noinline)) static int outer(const struct joined *p) { return p->a_b; }
__attribute__((noinline)) static int third(const struct joined *p) { return p->a_b_2; }

int main(void) {
    int a[4] = {1, 2, 3, 4};
    printf("%d %d %d\n", plain((struct item *)a), wide(a), renamed(a));
    set((struct item *)a, 20);
    set_wide(a, 30);
    printf("%d %d %d %d\n", a[0], a[1], a[2], a[3]);
    struct { long l; int i; } b = {5, 6};
    printf("%ld %d\n", longer(&b), local(1));
    struct joined x = {{1}, 2, 3};
    printf("%d %d %d\n", inner(&x), outer(&x), third(&x));
    return 0;
}
