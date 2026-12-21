#include <stdio.h>
#include <stdint.h>
struct S0 {
   const volatile signed f0 : 19;
   volatile signed f1 : 28;
   unsigned f2 : 14;
   unsigned f3 : 2;
   signed f4 : 9;
   const volatile signed f5 : 28;
   volatile signed f6 : 10;
   const uint64_t  f7;
   volatile int16_t  f8;
   unsigned f9 : 7;
};
static struct S0 g_89 = {-155,3027,90,1,-1,10042,-25,0x03C69C835A82D269LL,-17130,114};
static struct S0 *g_88 = &g_89;
int packed(void);
int main(void) {
  packed();
  printf("%d %d %u %u %d %d %d %llx %d %u %zu\n", g_89.f0, g_89.f1, g_89.f2, g_89.f3, g_89.f4, g_89.f5, g_89.f6,
         (unsigned long long)g_89.f7, g_89.f8, g_89.f9, sizeof(struct S0));
  g_88->f1 = -5; g_88->f4 = 100; g_88->f9 = 3;
  printf("%d %d %u %u %d %d %d %d %u\n", g_89.f0, g_89.f1, g_89.f2, g_89.f3, g_89.f4, g_89.f5, g_89.f6, g_89.f8, g_89.f9);
  return 0;
}

// packed: bit-fields in byte-array storage (9 and 5 bytes)
#pragma pack(push)
#pragma pack(1)
struct P0 {
  signed f0 : 19;
  signed f1 : 28;
  unsigned f2 : 14;
  unsigned f3 : 2;
  signed f4 : 9;
  signed f5 : 28;
  signed f6 : 10;
  uint64_t f7;
};
#pragma pack(pop)
static struct P0 p0 = {-155, 3027, 90, 1, -1, 10042, -25, 7};
int packed(void) {
  p0.f1 = -77;
  p0.f4 = 3;
  printf("%d %d %u %u %d %d %d %d %zu\n", p0.f0, p0.f1, p0.f2, p0.f3, p0.f4, p0.f5, p0.f6, (int)p0.f7, sizeof p0);
  return 0;
}
