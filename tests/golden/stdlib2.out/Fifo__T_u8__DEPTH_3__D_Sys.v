`timescale 1ns / 1ns
module Fifo__T_u8__DEPTH_3__D_Sys (
    input wire clk,
    input wire rst,
    input wire src_valid,
    input wire [7:0] src_data,
    input wire dst_ready,
    output wire src_ready,
    output wire dst_valid,
    output wire [7:0] dst_data
);
    /* verilator lint_off CMPCONST */
    /* verilator lint_off UNSIGNED */
    reg [7:0] words [0:2];
    reg [1:0] head;
    initial head = 2'd0;
    reg [1:0] tail;
    initial tail = 2'd0;
    reg [1:0] count;
    initial count = 2'd0;
    wire _t10 = count != 2'd3;
    wire _t12 = count != 2'd0;
    wire push = src_valid & _t10;
    wire [1:0] _t21 = 2'd3 - 2'd1;
    wire pop = dst_ready & _t12;
    always @(posedge clk) begin
        if (rst) begin
            head <= 2'd0;
            tail <= 2'd0;
            count <= 2'd0;
        end else begin
            head <= pop ? (_t21 <= head ? head - _t21 : head + 2'd1) : head;
            tail <= push ? (_t21 <= tail ? tail - _t21 : tail + 2'd1) : tail;
            count <= push & ~pop ? count + 2'd1 : pop & ~push ? count - 2'd1 : count;
        end
    end
    always @(posedge clk) begin
        if (push ? 1'b1 : 1'b0) words[tail] <= src_data;
    end
    assign src_ready = _t10;
    assign dst_valid = _t12;
    assign dst_data = words[head];
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
