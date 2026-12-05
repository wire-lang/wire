`timescale 1ns / 1ns
module rose__D_Sys (
    input wire clk,
    input wire rst,
    input wire x,
    output wire y
);
    wire _t3;
    wire _t4 = ~_t3;
    wire _t5 = x & _t4;
    wire _t1 = _t5;
    wire _t2 = x;
    past__N_1__T_bool__D_Sys _i0_1 (.clk(clk), .rst(rst), .x(_t2), .y(_t3));
    assign y = _t1;
endmodule
