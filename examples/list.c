// A linked list: build it from the arguments, add up its values.
// args: 3 4 5
#include <stdio.h>
#include <stdlib.h>

struct node {
    int value;
    struct node *next;
};

int sum(const struct node *n) {
    int s = 0;
    while (n) {
        s += n->value;
        n = n->next;
    }
    return s;
}

int main(int argc, char **argv) {
    struct node *list = NULL;
    for (int i = 1; i < argc; i++) {
        struct node *n = malloc(sizeof *n);
        n->value = atoi(argv[i]);
        n->next = list;
        list = n;
    }
    printf("%d\n", sum(list));
    return 0;
}
