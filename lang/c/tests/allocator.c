// Records on the heap behind an allocator like SQLite's (a size header
// before each object; slots carved from one buffer, a freed slot's first
// bytes the free list's link): views over the allocator's bytes. Byte
// operations (the allocator's, memset, memcpy, struct copies) and views
// see and change the same values.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct item {
  int id;
  double weight;
  const char *name;
  int tags[3];
};

struct holder {          // has a record inside
  long before;
  struct item it;
};

static struct item g_first = {1, 0.5, "first", {1, 2, 3}};

// the allocator: slots from one buffer, then malloc with a header
typedef struct slot { struct slot *next; } slot;
static char pool[4 * 64];
static slot *free_slots;
static long used;

static void *xalloc(size_t n) {
  if (n <= 64 && free_slots) {
    slot *s = free_slots;
    free_slots = s->next;
    return s;
  }
  long *h = malloc(n + 8);
  h[0] = (long)n;
  used += (long)n;
  return h + 1;
}

static void xfree(void *p) {
  if ((char *)p >= pool && (char *)p < pool + sizeof pool) {
    slot *s = p;                 // the freed object's bytes: a link now
    s->next = free_slots;
    free_slots = s;
    return;
  }
  long *h = (long *)p - 1;
  used -= h[0];
  free(h);
}

static struct item *new_item(int id, const char *name) {
  struct item *it = xalloc(sizeof *it);
  memset(it, 0, sizeof *it);
  it->id = id;
  it->name = name;
  it->weight = id * 1.5;
  return it;
}

static double score(const struct item *it) {
  return it->id * 10 + it->weight + it->tags[0] + it->tags[1] + it->tags[2];
}

int main(void) {
  for (int i = 3; i >= 0; i--) {   // the pool's slots
    slot *s = (slot *)(pool + 64 * i);
    s->next = free_slots;
    free_slots = s;
  }
  struct item *a[6];
  for (int i = 0; i < 6; i++) {    // 4 from the pool, 2 from malloc
    a[i] = new_item(i, i % 2 ? "odd" : "even");
    a[i]->tags[i % 3] = i;
  }
  xfree(a[1]);                     // its slot's first bytes: a link
  a[1] = new_item(7, "seven");     // the same slot again
  struct item copy = *a[4];        // struct copy (bytes)
  copy.id += 100;
  struct holder h = {9, g_first};
  h.it.tags[2] += 40;
  struct item *arr = calloc(3, sizeof *arr);
  memcpy(&arr[2], a[5], sizeof arr[2]);
  arr[2].weight *= 2;
  double t = score(&g_first) + score(&copy) + score(&h.it) + score(&arr[2]);
  for (int i = 0; i < 6; i++) {
    printf("%d %s %.1f %d%d%d\n", a[i]->id, a[i]->name, a[i]->weight, a[i]->tags[0], a[i]->tags[1], a[i]->tags[2]);
    xfree(a[i]);
  }
  printf("%.2f %ld %ld %s\n", t, used, h.before, h.it.name);
  free(arr);
  return 0;
}
