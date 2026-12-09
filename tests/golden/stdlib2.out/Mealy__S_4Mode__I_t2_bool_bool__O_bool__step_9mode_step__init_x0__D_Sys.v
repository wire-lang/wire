// Mealy::<Mode, (bool, bool), bool, mode_step, Mode::Idle, Sys>  (<std>/fsm.wire)
`timescale 1ns / 1ns
module Mealy__S_4Mode__I_t2_bool_bool__O_bool__step_9mode_step__init_x0__D_Sys (
    input wire clk,
    input wire rst,
    input wire [1:0] x,
    output wire y
);
    localparam Mode_Idle = 1'b0;
    localparam Mode_Send = 1'b1;
    reg state;
    initial state = 1'b0;
    wire [1:0] next_t0 = {Mode_Send, 1'b1};
    wire [1:0] next_t1 = x[1] ? next_t0 : {Mode_Idle, 1'b0};
    wire [1:0] next_t2 = state == Mode_Idle ? next_t1 : x[0] ? {Mode_Idle, 1'b1} : next_t0;
    wire \output = next_t2[0];
    wire next = next_t2[1];
    always @(posedge clk) begin
        if (rst) begin
            state <= 1'b0;
        end else begin
            state <= next;
        end
    end
    assign y = \output ;
endmodule
