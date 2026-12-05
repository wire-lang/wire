`timescale 1ns / 1ns
module Mealy__S_4Mode__I_t2_bool_bool__O_bool__step_9mode_step__init_x0__D_Sys (
    input wire clk,
    input wire rst,
    input wire [1:0] x,
    output wire y
);
    reg state;
    initial state = 1'd0;
    wire _t5 = 1'd0;
    wire _t6 = state == _t5;
    wire _t3 = x[1];
    wire _t7 = 1'd1;
    wire _t8 = 1'd1;
    wire [1:0] _t9 = {_t7, _t8};
    wire _t10 = 1'd0;
    wire _t11 = 1'd0;
    wire [1:0] _t12 = {_t10, _t11};
    wire [1:0] _t13 = _t3 ? _t9 : _t12;
    wire _t4 = x[0];
    wire _t14 = 1'd0;
    wire _t15 = 1'd1;
    wire [1:0] _t16 = {_t14, _t15};
    wire _t17 = 1'd1;
    wire _t18 = 1'd1;
    wire [1:0] _t19 = {_t17, _t18};
    wire [1:0] _t20 = _t4 ? _t16 : _t19;
    wire [1:0] _t21 = _t6 ? _t13 : _t20;
    wire _t24 = _t21[0];
    wire \output = _t24;
    wire _t1 = \output ;
    wire _t22 = _t21[1];
    wire next = _t22;
    always @(posedge clk) begin
        if (rst) begin
            state <= 1'd0;
        end else begin
            state <= next;
        end
    end
    assign y = _t1;
endmodule
