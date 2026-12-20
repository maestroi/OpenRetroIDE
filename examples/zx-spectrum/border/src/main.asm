; ZX Spectrum 48K example: white border, one bright white screen cell, loop.
        ORG 0x8000
START:  LD A,7
        OUT (0xFE),A
        LD HL,0x4000
        LD (HL),0xFF
        LD A,0x47
        LD HL,0x5800
        LD (HL),A
LOOP:   JR LOOP
        END
