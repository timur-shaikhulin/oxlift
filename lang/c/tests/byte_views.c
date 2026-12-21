// Records C also reads and writes as bytes: through char *, a partial
// memset or memcpy, a void * carrying other types, casts between records.
// A record's view and its bytes are the same memory (D29). Every
// way below of reaching a record's bytes must give the C build's output.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct pt {
  int x, y;
};

struct rec {
  int n;
  short s;
  char name[12];
  struct pt at;
  double d;
  struct rec *next;
};

// a byte view: the object's bytes hashed
static unsigned hash(const void *p, size_t n) {
  const unsigned char *b = p;
  unsigned h = 2166136261u;
  for (size_t i = 0; i < n; i++)
    h = (h ^ b[i]) * 16777619u;
  return h;
}

// C's inheritance: a base record as the first member
struct base {
  int kind;
  int refs;
};
struct derived {
  struct base b;
  double value;
  char tag[8];
};

static double value_of(struct base *b) {
  return b->kind == 2 ? ((struct derived *)b)->value : -1;   // a downcast
}

// a scalar member's address goes out
static void bump(int *p, int by) { *p += by; }

// by value: in, out
static struct pt moved(struct pt p, int dx) {
  p.x += dx;
  return p;
}

static int by_x(const void *a, const void *b) {
  return ((const struct pt *)a)->x - ((const struct pt *)b)->x;
}

// a generic container: void * that carries several record types
struct slot {
  void *data;
  int type;
};

int main(void) {
  struct rec *r = malloc(sizeof *r);
  memset(r, 0, sizeof *r);
  r->n = 7;
  r->s = -3;
  strcpy(r->name, "seven");                         // the C library writes a member
  r->at.x = 10;
  r->at.y = 20;
  r->d = 2.5;
  printf("hash1 %08x\n", hash(r, sizeof *r));       // read as bytes
  r->n = 8;                                         // a field written, then bytes again
  printf("hash2 %08x\n", hash(r, sizeof *r));

  // byte writes, then fields read
  memset(&r->at, 0, sizeof r->at);                  // part of the object
  printf("at %d %d n %d\n", r->at.x, r->at.y, r->n);
  ((unsigned char *)r)[0] = 42;                     // one byte of n
  printf("n %d name %s len %zu\n", r->n, r->name, strlen(r->name));
  memcpy(&r->d, &(double){9.25}, sizeof(double));   // a field range
  printf("d %.2f\n", r->d);

  // a scalar member's address
  bump(&r->n, 5);
  short *ps = &r->s;
  *ps = 100;
  printf("n %d s %d\n", r->n, r->s);

  // by value
  struct pt p = r->at;
  p = moved(p, 3);
  r->at = p;
  struct rec copy = *r;                             // the whole object
  copy.n += 1000;
  printf("at %d %d copy.n %d r.n %d\n", r->at.x, r->at.y, copy.n, r->n);
  printf("same %d\n", memcmp(&copy.at, &r->at, sizeof r->at) == 0);

  // a struct made from bytes: in a byte buffer
  unsigned char *buf = malloc(64);
  memset(buf, 0, 64);
  struct pt *q = (struct pt *)(buf + 8);
  q->x = 0x01020304;
  q->y = -1;
  printf("bytes %02x %02x %02x %02x %02x\n", buf[8], buf[9], buf[10], buf[11], buf[12]);
  buf[9] = 0xff;
  printf("q %08x %d\n", (unsigned)q->x, q->y);

  // downcasts
  struct derived *dv = calloc(1, sizeof *dv);
  dv->b.kind = 2;
  dv->value = 1.5;
  struct base *bp = &dv->b;
  bp->refs++;
  printf("value %.1f refs %d\n", value_of(bp), dv->b.refs);

  // void * carrying several types
  struct slot slots[3] = {{r, 1}, {dv, 2}, {q, 3}};
  for (int i = 0; i < 3; i++) {
    switch (slots[i].type) {
    case 1: ((struct rec *)slots[i].data)->n++; break;
    case 2: ((struct derived *)slots[i].data)->value *= 2; break;
    case 3: ((struct pt *)slots[i].data)->y += 10; break;
    }
  }
  printf("n %d value %.1f y %d\n", r->n, dv->value, q->y);

  // the C library sorts an array of structs
  struct pt arr[5] = {{5, 0}, {3, 1}, {9, 2}, {1, 3}, {7, 4}};
  struct pt *heap = malloc(sizeof arr);
  memcpy(heap, arr, sizeof arr);
  heap[2].y = 99;
  qsort(heap, 5, sizeof *heap, by_x);
  for (int i = 0; i < 5; i++)
    printf("%d:%d ", heap[i].x, heap[i].y);
  printf("\n");

  // a linked list through the heap, freed
  r->next = malloc(sizeof *r);
  memcpy(r->next, r, sizeof *r);
  r->next->n = -1;
  r->next->next = NULL;
  printf("list %d %d %s\n", r->n, r->next->n, r->next->name);
  free(r->next);
  free(r);
  free(dv);
  free(buf);
  free(heap);
  return 0;
}
