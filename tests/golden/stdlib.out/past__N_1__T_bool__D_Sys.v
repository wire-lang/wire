`timescale 1ns / 1ns
module past__N_1__T_bool__D_Sys (
    input wire clk,
    input wire rst,
    input wire x,
    output wire y
);
    wire _t3;
    wire _t1 = _t3;
    wire _t2 = x;
    delay__N_1__T_bool__D_Sys _i0 (.clk(clk), .rst(rst), .x(_t2), .y(_t3));
    assign y = _t1;
endmodule
