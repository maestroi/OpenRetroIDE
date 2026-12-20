; Original playable CHIP-8 example: a simple paddle controlled by keys 4 and 6.
.org 0x200

start:
    CLS
    LD V0, 0x1C
    LD V1, 0x1C
    LD V6, 0x20
    LD V7, 0x08

loop:
    LD V4, 4
    SKP V4
    JP check_right
    ADD V0, 0xFF
check_right:
    LD V5, 6
    SKP V5
    JP draw
    ADD V0, 1
draw:
    CLS
    LD I, paddle
    DRW V0, V1, 2
    LD I, ball
    DRW V6, V7, 1
    JP loop

    .sprite paddle, 0x80, 0x80
    .sprite ball, 0x80
