; Original CHIP-8 example: draw a four-row sprite and keep it on screen.
.org 0x200

start:
    CLS
    LD V0, 0x10
    LD V1, 0x08
    LD I, mark
    DRW V0, V1, 4
loop:
    JP loop

    .sprite mark, 0xC0, 0xC0, 0x3C, 0x3C
