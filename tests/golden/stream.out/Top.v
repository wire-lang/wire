`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire dst_ready,
    output wire dst_valid,
    output wire [7:0] dst_data,
    output wire taken
);
    wire _t5;
    wire _t11;
    wire _t17;
    wire [7:0] _t6;
    wire [7:0] _t12;
    wire [7:0] _t18;
    wire _t10;
    wire _t16;
    Counter _i0 (.clk(clk), .rst(rst), .out_ready(_t10), .out_valid(_t5), .out_data(_t6));
    Skid__T_u8 _i1 (.clk(clk), .rst(rst), .src_valid(_t5), .src_data(_t6), .dst_ready(_t16), .src_ready(_t10), .dst_valid(_t11), .dst_data(_t12));
    Skid__T_u8 _i2 (.clk(clk), .rst(rst), .src_valid(_t11), .src_data(_t12), .dst_ready(dst_ready), .src_ready(_t16), .dst_valid(_t17), .dst_data(_t18));
    assign dst_valid = _t17;
    assign dst_data = _t18;
    assign taken = _t17 & dst_ready;
endmodule
