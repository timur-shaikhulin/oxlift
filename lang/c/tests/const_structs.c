// Constant structs as values: returned through a pointer, and the pair of a
// checked addition where one way into a block knows it (issue 57).
#include <stdio.h>
#include <string.h>

struct point { long x, y; };
struct mixed { long n; double d; };

static struct point corner(void) { return (struct point){3, 4}; }
static struct point origin(void) { return (struct point){0, 0}; }
static struct mixed half(void) { return (struct mixed){-1, 0.5}; }
struct point (*volatile place[2])(void) = {corner, origin};
struct mixed (*volatile mixed)(void) = half;

__attribute__((noinline)) static struct point pick(int n) {
    if (n == 0) return (struct point){1, 2};
    if (n == 1) return (struct point){-1, -2};
    struct point p = place[0]();
    p.x += n;
    return p;
}

__attribute__((noinline)) static int size(const char *s, size_t *out) {
    size_t total = 0;
    if (s)
        total = strlen(s);
    return __builtin_add_overflow(total, (size_t)1, out);
}

int main(void) {
    for (int k = 0; k < 2; k++) {
        struct point p = place[k]();
        printf("%ld %ld\n", p.x, p.y);
    }
    struct mixed m = mixed();
    printf("%ld %g\n", m.n, m.d);
    for (int n = 0; n < 4; n++) {
        struct point p = pick(n);
        printf("%ld %ld\n", p.x, p.y);
    }
    size_t n;
    int bad = size("a\\b", &n);
    printf("%d %zu\n", bad, n);
    bad = size(NULL, &n);
    printf("%d %zu\n", bad, n);
    return 0;
}
