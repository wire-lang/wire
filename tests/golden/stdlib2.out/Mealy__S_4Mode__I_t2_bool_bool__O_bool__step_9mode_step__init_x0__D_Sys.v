`timescale 1ns / 1ns
module Mealy__S_4Mode__I_t2_bool_bool__O_bool__step_9mode_step__init_x0__D_Sys (
    input wire clk,
    input wire rst,
    input wire [1:0] x,
    output wire y
);
    reg state;
    initial state = 1'b0;
    wire [1:0] _t9 = {1'b1, 1'b1};
    wire [1:0] _t21 = state == 1'b0 ? (x[1] ? _t9 : {1'b0, 1'b0}) : x[0] ? {1'b0, 1'b1} : _t9;
    wire \output = _t21[0];
    wire next = _t21[1];
    always @(posedge clk) begin
        if (rst) begin
            state <= 1'b0;
        end else begin
            state <= next;
        end
    end
    assign y = \output ;
endmodule
