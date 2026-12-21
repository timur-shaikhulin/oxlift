// Place parameters: a pointer parameter only used as a
// place is generic over where it points, so callers lend Rust locals and
// pass checked memory alike: a scalar (`impl crt::Place<T>`, also a local
// read as another scalar of its size), a struct (`impl crt::Bytes`, its
// members through its views), NULL, calls through function pointers. Each
// must give the C build's output.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct acc { int n; long sum; unsigned seen : 1, big : 1; double last; };

static void acc_init(struct acc *a) {
  memset(a, 0, sizeof *a);
}

static void acc_add(struct acc *a, long v) {
  a->n++;
  a->sum += v;
  a->seen = 1;
  if (v > 100)
    a->big = 1;
  a->last = (double)v / 2;
}

static void acc_add_twice(struct acc *a, long v) {   // lent on
  acc_add(a, v);
  acc_add(a, v + 1);
}

static long acc_total(const struct acc *a) {
  if (!a)
    return -1;
  return a->sum * 1000 + a->n * 10 + a->seen + a->big;
}

static void acc_copy(struct acc *to, const struct acc *from) {
  *to = *from;                 // a whole copy between two places
}

// a scalar place reached by a local of another type: (unsigned *)&x
static void set_bits(unsigned *p, unsigned v) {
  *p = v;
}

// called with a local, with heap memory and through a function pointer
static void twice(int *p) {
  *p *= 2;
}

int main(void) {
  struct acc local;
  acc_init(&local);
  acc_add(&local, 5);
  acc_add_twice(&local, 200);
  struct acc *heap = malloc(sizeof *heap);
  acc_init(heap);
  acc_add(heap, 7);
  acc_copy(&local, heap);      // memory into a local
  acc_add(&local, 1);
  acc_copy(heap, &local);      // a local into memory
  printf("totals %ld %ld %ld\n", acc_total(&local), acc_total(heap), acc_total(0));
  printf("last %.1f\n", heap->last);
  free(heap);

  int x = -1;
  set_bits((unsigned *)&x, 0x7fffffffu);
  printf("bits %d\n", x);

  int y = 21;
  int *z = malloc(sizeof *z);
  *z = 4;
  twice(&y);
  twice(z);
  void (*f)(int *) = twice;
  f(z);
  printf("twice %d %d\n", y, *z);
  free(z);
  return 0;
}
