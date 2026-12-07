`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [7:0] a,
    input wire [7:0] b,
    output wire [7:0] sum,
    output wire [7:0] diff,
    output wire [3:0] fast,
    output wire [3:0] slow
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    localparam [1:0] Op_Add = 2'd0;
    localparam [1:0] Op_Sub = 2'd1;
    localparam [1:0] Op_Xor = 2'd2;
    wire [7:0] _t9 = a + b;
    wire [7:0] _t12 = a - b;
    wire [7:0] _t13 = a ^ b;
    wire [1:0] op = b < a ? Op_Sub : Op_Xor;
    wire op_is_Sub = op == Op_Sub;
    wire [3:0] _t34;
    wire [3:0] _t35;
    Counter__S_3 _i0 (.clk(clk), .rst(rst), .n(_t34));
    Counter _i1 (.clk(clk), .rst(rst), .n(_t35));
    assign sum = Op_Add == Op_Add ? _t9 : Op_Add == Op_Sub ? _t12 : _t13;
    assign diff = op_is_Sub ? (op == Op_Add ? _t9 : op_is_Sub ? _t12 : _t13) : 8'd0;
    assign fast = _t34;
    assign slow = _t35;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
