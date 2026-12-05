`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire en,
    output wire [3:0] n
);
    wire [3:0] _t3;
    wire [3:0] _t1 = _t3;
    wire _t2 = en;
    Count _i0 (.clk(clk), .rst(rst), .en(_t2), .n(_t3));
    assign n = _t1;
endmodule
