`timescale 1ns / 1ns
module Top (
    input wire clk,
    /* verilator lint_off UNUSEDSIGNAL */
    input wire rst,
    /* verilator lint_on UNUSEDSIGNAL */
    input wire cclk,
    input wire crst,
    input wire [7:0] d,
    input wire sel,
    output wire [7:0] held,
    output wire [15:0] joined,
    output wire [7:0] low,
    output wire [7:0] picked,
    output wire [3:0] warm
);
    reg [7:0] free;
    reg [3:0] w;
    wire [15:0] _t9 = {free, d};
    wire [3:0] _t14 = w + 4'd1;
    always @(posedge clk) begin
        free <= d;
    end
    always @(posedge cclk) begin
        if (crst) begin
            w <= 4'd9;
        end else begin
            w <= _t14;
        end
    end
    assign held = free;
    assign joined = _t9;
    assign low = _t9[7:0];
    assign picked = sel ? d : {8{1'bx}};
    assign warm = w;
endmodule
