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
    wire [1:0] _t9 = 2'd3;
    wire _t10 = count != _t9;
    wire _t3 = _t10;
    wire [1:0] _t11 = 2'd0;
    wire _t12 = count != _t11;
    wire _t4 = _t12;
    wire [7:0] _t13 = words[head];
    wire [7:0] _t5 = _t13;
    wire [1:0] _t14 = 2'd3;
    wire _t15 = count != _t14;
    wire _t16 = src_valid & _t15;
    wire push = _t16;
    wire _t18 = 1'd1;
    wire [1:0] _t19 = 2'd1;
    wire [1:0] _t20 = 2'd3;
    wire [1:0] _t21 = _t20 - _t19;
    wire _t22 = _t21 <= tail;
    wire [1:0] _t23 = tail - _t21;
    wire [1:0] _t24 = tail + _t19;
    wire [1:0] _t25 = _t22 ? _t23 : _t24;
    wire [1:0] _t26 = push ? _t25 : tail;
    wire _t27 = 1'd0;
    wire _t28 = push ? _t18 : _t27;
    wire [1:0] _t29 = 2'd0;
    wire _t30 = count != _t29;
    wire _t31 = dst_ready & _t30;
    wire pop = _t31;
    wire [1:0] _t33 = 2'd1;
    wire [1:0] _t34 = 2'd3;
    wire [1:0] _t35 = _t34 - _t33;
    wire _t36 = _t35 <= head;
    wire [1:0] _t37 = head - _t35;
    wire [1:0] _t38 = head + _t33;
    wire [1:0] _t39 = _t36 ? _t37 : _t38;
    wire [1:0] _t40 = pop ? _t39 : head;
    wire _t41 = ~pop;
    wire _t42 = push & _t41;
    wire [1:0] _t43 = 2'd1;
    wire [1:0] _t44 = count + _t43;
    wire _t45 = ~push;
    wire _t46 = pop & _t45;
    wire [1:0] _t47 = 2'd1;
    wire [1:0] _t48 = count - _t47;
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
    assign src_ready = _t3;
    assign dst_valid = _t4;
    assign dst_data = _t5;
    /* verilator lint_on UNSIGNED */
    /* verilator lint_on CMPCONST */
endmodule
