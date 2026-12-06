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
    wire _t15 = count != 2'd3;
    wire push = src_valid & _t15;
    wire [1:0] _t21 = 2'd3 - 2'd1;
    wire _t22 = _t21 <= tail;
    wire [1:0] _t23 = tail - _t21;
    wire [1:0] _t24 = tail + 2'd1;
    wire [1:0] _t25 = _t22 ? _t23 : _t24;
    wire [1:0] _t26 = push ? _t25 : tail;
    wire _t28 = push ? 1'd1 : 1'd0;
    wire _t30 = count != 2'd0;
    wire pop = dst_ready & _t30;
    wire [1:0] _t35 = 2'd3 - 2'd1;
    wire _t36 = _t35 <= head;
    wire [1:0] _t37 = head - _t35;
    wire [1:0] _t38 = head + 2'd1;
    wire [1:0] _t39 = _t36 ? _t37 : _t38;
    wire [1:0] _t40 = pop ? _t39 : head;
    wire _t41 = ~pop;
    wire _t42 = push & _t41;
    wire [1:0] _t44 = count + 2'd1;
    wire _t45 = ~push;
    wire _t46 = pop & _t45;
    wire [1:0] _t48 = count - 2'd1;
    wire [1:0] _t49 = _t46 ? _t48 : count;
    wire [1:0] _t50 = _t42 ? _t44 : _t49;
    always @(posedge clk) begin
        if (rst) begin
            head <= 2'd0;
            tail <= 2'd0;
            count <= 2'd0;
        end else begin
            head <= _t40;
            tail <= _t26;
            count <= _t50;
        end
    end
    always @(posedge clk) begin
        if (_t28) words[tail] <= src_data;
    end
    assign src_ready = count != 2'd3;
    assign dst_valid = count != 2'd0;
    assign dst_data = words[head];
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
