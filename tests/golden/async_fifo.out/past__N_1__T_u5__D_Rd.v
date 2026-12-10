// past::<1, u<5>, Rd>  (<std>/root.wire)
`timescale 1ns / 1ns
module past__N_1__T_u5__D_Rd (
    /* verilator lint_off SYNCASYNCNET */
    input wire rclk,
    input wire rrst_n,
    input wire [4:0] x,
    output wire [4:0] y
);
    reg age;
    wire [4:0] held_y;
    delay__N_1__T_u5__D_Rd held (.rclk(rclk), .x(x), .y(held_y));
    wire y_t0 = age == 1'b1;
    always @(posedge rclk or negedge rrst_n) begin
        if (!rrst_n) begin
            age <= 1'b0;
        end else begin
            age <= y_t0 ? age : age + 1'b1;
        end
    end
    assign y = y_t0 ? held_y : {5{1'bx}};
    /* verilator lint_on SYNCASYNCNET */
endmodule
