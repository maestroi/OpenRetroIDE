; Z80 CP/M example: use a Z80-only indexed load, then print through BDOS fn 9.
BDOS    EQU 5
        ORG 0x100
START:  LD IX,MSG
        LD DE,MSG
        LD C,9
        CALL BDOS
        HALT
MSG:    DB 'Z80 FROM RETROIDE',13,10,'$'
        END
