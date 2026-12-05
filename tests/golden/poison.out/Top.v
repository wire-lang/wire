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
    wire [7:0] _t2 = free;
    wire [15:0] _t9 = {free, d};
    wire [15:0] _t3 = _t9;
    wire [7:0] _t10 = _t3[7:0];
    wire [7:0] _t4 = _t10;
    wire [7:0] _t11 = {8{1'bx}};
    wire [7:0] _t12 = sel ? d : _t11;
    wire [7:0] _t5 = _t12;
    wire [3:0] _t6 = w;
    wire [3:0] _t13 = 4'd1;
    wire [3:0] _t14 = w + _t13;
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
    assign held = _t2;
    assign joined = _t3;
    assign low = _t4;
    assign picked = _t5;
    assign warm = _t6;
endmodule
