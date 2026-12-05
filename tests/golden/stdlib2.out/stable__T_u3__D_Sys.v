`timescale 1ns / 1ns
module stable__T_u3__D_Sys (
    input wire clk,
    input wire rst,
    input wire [2:0] x,
    output wire y
);
    wire [2:0] _t3;
    wire _t4 = x == _t3;
    wire _t1 = _t4;
    wire [2:0] _t2 = x;
    past__N_1__T_u3__D_Sys _i0_1 (.clk(clk), .rst(rst), .x(_t2), .y(_t3));
    assign y = _t1;
endmodule
