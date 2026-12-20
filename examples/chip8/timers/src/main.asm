; Original CHIP-8 example: start delay and sound timers, then wait forever.
.org 0x200

start:
    CLS
    LD V0, 30
    LD DT, V0
    LD ST, V0
    LD I, bar
    LD V1, 0x10
    LD V2, 0x10
    DRW V1, V2, 4
loop:
    JP loop

    .sprite bar, 0x81, 0x42, 0x24, 0x18
