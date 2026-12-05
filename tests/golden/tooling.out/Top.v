`timescale 1ns / 1ns
module Top (
    input wire clk,
    input wire rst,
    input wire [3:0] a,
    input wire [1:0] sel,
    output wire [3:0] total,
    output wire [3:0] picked
);
    reg [3:0] store [0:3];
    initial begin
        store[0] = 4'd1;
        store[1] = 4'd2;
        store[2] = 4'd3;
        store[3] = 4'd4;
    end
    reg [3:0] _t10;
    reg [3:0] sum_q;
    initial sum_q = 4'd0;
    wire [3:0] _t2 = sum_q;
    wire [3:0] _t3 = _t10;
    wire [3:0] _t4 = a;
    wire [3:0] _t5;
    wire [3:0] _t7 = _t5 ^ a;
    wire [3:0] sum_q_1 = _t7;
    wire [3:0] _t9 = _t5 + sum_q_1;
    always @(posedge clk) begin
        if (rst) begin
            sum_q <= 4'd0;
        end else begin
            sum_q <= _t9;
        end
    end
    always @(posedge clk) begin
        _t10 <= store[sel];
    end
    Accumulate u_acc (.clk(clk), .rst(rst), .x(_t4), .y(_t5));
    assign total = _t2;
    assign picked = _t3;
endmodule
