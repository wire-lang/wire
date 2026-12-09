// Top  (tooling.wire)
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
    reg [3:0] store_rdata;
    reg [3:0] sum_q;
    initial sum_q = 4'd0;
    wire [3:0] u_acc_y;
    Accumulate u_acc (.clk(clk), .rst(rst), .x(a), .y(u_acc_y));
    wire [3:0] sum_q_1 = u_acc_y ^ a;
    always @(posedge clk) begin
        if (rst) begin
            sum_q <= 4'd0;
        end else begin
            sum_q <= u_acc_y + sum_q_1;
        end
    end
    always @(posedge clk) begin
        store_rdata <= store[sel];
    end
    assign total = sum_q;
    assign picked = store_rdata;
endmodule
