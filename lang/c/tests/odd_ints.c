// Integers of widths Rust has no type for (_BitInt, bit-fields): each operation keeps C's bits and sign.
#include <stdio.h>
#include <string.h>
#define T(N) \
__attribute__((noinline)) static void s##N(signed _BitInt(N) a, signed _BitInt(N) b, unsigned _BitInt(N) *m) { \
  unsigned _BitInt(N) ua = a, ub = b; int k = (int)(ub % N); \
  signed _BitInt(N) r[14]; r[0] = (signed _BitInt(N))(ua + ub); r[1] = (signed _BitInt(N))(ua - ub); r[2] = (signed _BitInt(N))(ua * ub); \
  r[3] = b && b != -1 ? a / b : 1; r[4] = b && b != -1 ? a % b : 1; r[5] = (signed _BitInt(N))(ub ? ua / ub : 2); r[6] = (signed _BitInt(N))(ub ? ua % ub : 3); \
  r[7] = a >> k; r[8] = (signed _BitInt(N))(ua >> k); r[9] = (signed _BitInt(N))(ua << k); r[10] = a < b ? a : b; r[11] = (signed _BitInt(N))(ua < ub ? ua : ub); \
  r[12] = (signed _BitInt(N))(long)(double)(a / 3); r[13] = (signed _BitInt(N))(ua ^ (ub | 5)); \
  for (int i = 0; i < 14; i++) { *m ^= (unsigned _BitInt(N))r[i]; printf("%lld:%d ", (long long)r[i], r[i] < 0); } printf(#N "\n"); }
T(7) T(13) T(24) T(37) T(48) T(63) T(65) T(100) T(127)
struct b { unsigned a : 3; signed c : 11; unsigned long d : 41; signed e : 5; };
__attribute__((noinline)) static void bits(struct b *p, int k) { p->a += k; p->c -= k * 77; p->d = p->d * 3 + p->c; p->e ^= k; printf("%u %d %lu %d\n", p->a, p->c, (unsigned long)p->d, p->e); }
__attribute__((noinline)) static unsigned long long be(const unsigned char *p) { return ((unsigned long long)p[0] << 40) | ((unsigned long long)p[1] << 32) | ((unsigned long long)p[2] << 24) | (p[3] << 16) | (p[4] << 8) | p[5]; }
int main(void) {
  long long v[] = {0, 1, -1, 5, -7, 1234567, -987654321, 0x7fffffffffffffffLL, 0x123456789abcdefLL, -0x7ffffffffffffff0LL};
#define C(N) { unsigned _BitInt(N) m = 0; for (int i = 0; i < 10; i++) for (int j = 0; j < 10; j++) s##N((signed _BitInt(N))v[i], (signed _BitInt(N))v[j], &m); printf("%llu\n", (unsigned long long)m); }
  C(7) C(13) C(24) C(37) C(48) C(63) C(65) C(100) C(127)
  struct b x; memset(&x, 0, sizeof x); for (int i = 0; i < 9; i++) bits(&x, i);
  printf("%llx\n", be((const unsigned char *)"\x81\x02\x83\x04\x85\x06"));
}
