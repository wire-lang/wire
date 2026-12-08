`timescale 1ns / 1ns
module Top (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire we,
    input wire [11:0] a,
    input wire [1:0] d,
    input wire [6:0] r,
    input wire [5:0] f,
    output wire [1:0] q,
    output wire [7:0] rom_q,
    output wire [7:0] file_q,
    output wire [7:0] end_q
);
    reg [1:0] ram [0:4095];
    integer ram_i;
    integer ram_j;
    initial begin
        ram[0] = 2'd1;
        ram[1] = 2'd1;
        ram[2] = 2'd1;
        ram[3] = 2'd1;
        ram[4] = 2'd1;
        for (ram_i = 0; ram_i < 3; ram_i = ram_i + 1) begin
            for (ram_j = 0; ram_j < 1024; ram_j = ram_j + 1) begin
                ram[5 + ram_i * 1024 + ram_j] = 2'd2;
            end
        end
        ram[3077] = 2'd2;
        ram[3078] = 2'd2;
        ram[3079] = 2'd2;
        ram[3080] = 2'd2;
        ram[3081] = 2'd2;
        ram[3082] = 2'd1;
        ram[3083] = 2'd3;
        for (ram_i = 0; ram_i < 1012; ram_i = ram_i + 1) begin
            ram[3084 + ram_i] = 2'd2;
        end
    end
    reg [7:0] rom [0:127];
    integer rom_i;
    initial begin
        for (rom_i = 0; rom_i < 50; rom_i = rom_i + 1) begin
            rom[rom_i] = 8'h5a;
        end
        rom[50] = 8'd1;
        for (rom_i = 0; rom_i < 60; rom_i = rom_i + 1) begin
            rom[51 + rom_i] = 8'h5a;
        end
        rom[111] = 8'd2;
        rom[112] = 8'd3;
        rom[113] = 8'h5a;
        rom[114] = 8'h5a;
        rom[115] = 8'h5a;
        rom[116] = 8'h5a;
        rom[117] = 8'h5a;
        rom[118] = 8'h5a;
        rom[119] = 8'h5a;
        rom[120] = 8'h5a;
        rom[121] = 8'h5a;
        rom[122] = 8'h5a;
        rom[123] = 8'h5a;
        rom[124] = 8'h5a;
        rom[125] = 8'h5a;
        rom[126] = 8'h5a;
        rom[127] = 8'h5a;
    end
    reg [7:0] tail [0:63];
    integer tail_i;
    initial begin
        for (tail_i = 0; tail_i < 39; tail_i = tail_i + 1) begin
            tail[tail_i] = 8'ha5;
        end
        tail[39] = 8'h3c;
    end
    always @(posedge clk) begin
        if (we ? 1'b1 : 1'b0) ram[a] <= d;
    end
    assign q = ram[a];
    assign rom_q = rom[r];
    assign file_q = tail[f];
    assign end_q = tail[f + 6'd1];
endmodule
