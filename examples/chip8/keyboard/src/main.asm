; Original CHIP-8 example: move a single dot with keys 4 (left) and 6 (right).
.org 0x200

start:
    CLS
    LD V0, 0x10
    LD V1, 0x10
    LD I, dot
    DRW V0, V1, 1

loop:
    LD V4, 4
    SKP V4
    JP no_left
    ADD V0, 0xFF
no_left:
    LD V5, 6
    SKP V5
    JP no_right
    ADD V0, 1
no_right:
    CLS
    LD I, dot
    DRW V0, V1, 1
    JP loop

    .sprite dot, 0x80
