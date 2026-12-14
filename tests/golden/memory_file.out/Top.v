// Top  (memory_file.wire)
`timescale 1ns / 1ns
module Top (
    input wire [8:0] a,
    input wire [2:0] t,
    output wire [11:0] q,
    output wire [11:0] next_q,
    output wire [11:0] \small
);
    reg [11:0] rom [0:511];
    initial $readmemh("Top.rom.mem", rom, 0, 299);
    reg [11:0] \table  [0:7];
    initial begin
        \table [0] = 12'd1;
        \table [1] = 12'd2;
        \table [2] = 12'd4;
        \table [3] = 12'd8;
        \table [4] = 12'h10;
        \table [5] = 12'h20;
        \table [6] = 12'h40;
        \table [7] = 12'h80;
    end
    assign q = rom[a];
    assign next_q = rom[a + 9'd1];
    assign \small = \table [t];
endmodule
