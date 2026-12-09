// Top  (src/root.wire)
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
    wire [3:0] Counter_0_n;
    Counter__S_3 Counter_0 (.clk(clk), .rst(rst), .n(Counter_0_n));
    wire [3:0] Counter_1_n;
    Counter Counter_1 (.clk(clk), .rst(rst), .n(Counter_1_n));
    wire [7:0] sum_t0 = a + b;
    wire [7:0] sum_t1 = a - b;
    wire [7:0] sum_t2 = a ^ b;
    wire [1:0] op = b < a ? Op_Sub : Op_Xor;
    wire op_is_Sub = op == Op_Sub;
    assign sum = Op_Add == Op_Add ? sum_t0 : Op_Add == Op_Sub ? sum_t1 : sum_t2;
    assign diff = op_is_Sub ? (op == Op_Add ? sum_t0 : op_is_Sub ? sum_t1 : sum_t2) : 8'd0;
    assign fast = Counter_0_n;
    assign slow = Counter_1_n;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
