"""Check painter visit order with nested floating layers and clipped subtrees."""
from random import Random

rng = Random(50)

def scene(n):
    # Assign a fresh layer to each floating subtree in pre-order.
    stack, layers, ends, hidden = [], [], [], set()
    top = 0
    for i in range(n):
        if i:
            while len(stack) > 1 and rng.random() < .55:
                ends[stack.pop()] = i
        layer = layers[stack[-1]] if stack else 0
        if i and rng.random() < .24:
            top += 1
            layer = top
        if rng.random() < .15:
            hidden.add(i)
        stack.append(i)
        layers.append(layer)
        ends.append(n)
    return layers, ends, hidden

def visits(tree, optimized):
    layers, ends, hidden = tree
    order = []
    count = 0
    n = len(layers)
    def paint(layer, i, stop):
        nonlocal count
        while i < stop:
            count += 1
            if layers[i] != layer:
                i = ends[i] if optimized else i+1
            elif i in hidden:
                i = ends[i]
            else:
                order.append(i)
                i += 1
    if optimized:
        paint(0,0,n)
        last = 0
        for i, layer in enumerate(layers):
            count += 1
            if layer > last:
                paint(layer, i, ends[i])
                last = layer
    else:
        for layer in range(max(layers)+1):
            paint(layer,0,n)
    return order, count

for _ in range(500):
    tree = scene(rng.randint(1,250))
    old, _ = visits(tree, False)
    new, work = visits(tree, True)
    assert old == new and work <= 3*len(tree[0])
print("500 nested scenes: identical declaration order and clipped visits")
for n in (100, 500, 2000):
    siblings = (list(range(n)), [n]+list(range(2,n+1)), set())
    old, before = visits(siblings, False)
    new, after = visits(siblings, True)
    assert old == new and before == n*n and after == 3*n-1
    print(n, "nodes:", before, "previous inspections,", after, "new inspections")
